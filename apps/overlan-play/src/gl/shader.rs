//! The picture filters' shader: one program, one triangle, drawn instead of
//! the copy that puts the picture in the window.
//!
//! It reads the picture's texture directly (no extra copy, no extra pass), so
//! a filter costs the window's pixels' worth of texture reads and nothing
//! else. The program is built the first time a filter other than "original"
//! is shown; if the graphics card refuses it, the filters are off and the
//! picture is copied as before.
//!
//! The core's context is shared, and cores keep track of what they set, so
//! the state the draw changes is put back exactly as it was ([`Saved`]).

use anyhow::{Result, anyhow};
use glow::HasContext;

use crate::filter::Filter;

const VERTEX: &str = r"#version 150
out vec2 v_uv;
void main() {
    // One triangle that covers the viewport: (0,0) (2,0) (0,2).
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    v_uv = p;
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
";

/// Modes of the fragment shader.
const SMOOTH: i32 = 0;
const CRT: i32 = 1;
const LCD: i32 = 2;

const FRAGMENT: &str = r"#version 150
uniform sampler2D u_picture;
uniform vec2 u_src;    // the picture's size, in texels
uniform vec2 u_tex;    // the texture's size (the picture is its top-left part)
uniform vec2 u_out;    // the shown picture's size, in window pixels
uniform float u_flip;  // 1 when the picture's first row is its top
uniform float u_cell;  // window pixels per cell of the CRT's mask
uniform int u_mode;
in vec2 v_uv;
out vec4 o_color;

vec3 fetch(vec2 p) {
    // Never blend with what lies beyond the picture's edge in the texture.
    p = clamp(p, vec2(0.5), u_src - 0.5);
    return texture(u_picture, p / u_tex).rgb;
}

// Where to read so a pixel stays flat in its middle and only blends with its
// neighbour across one window pixel: sharp edges, and no shimmer when the
// picture moves at a size that is not a whole multiple.
vec2 crisp(vec2 p, vec2 scale) {
    vec2 range = max(0.5 - 0.5 / scale, 0.0);
    vec2 d = fract(p) - 0.5;
    return floor(p) + (d - clamp(d, -range, range)) * scale + 0.5;
}

vec3 crt(vec2 p, vec2 scale) {
    // The beam is a little soft sideways and exact on each line.
    float x = crisp(p, max(scale * 0.7, vec2(1.0))).x;
    vec3 lin = fetch(vec2(x, floor(p.y) + 0.5));
    lin *= lin;
    // A line is a gaussian across; bright ones are wider (the glow).
    float luma = max(lin.r, max(lin.g, lin.b));
    float sigma = mix(0.27, 0.43, luma);
    float d = fract(p.y) - 0.5;
    float beam = exp(-(d * d) / (2.0 * sigma * sigma));
    // Lines need room: thinner than two window pixels they only shimmer.
    float lines = clamp((scale.y - 1.2) / 1.3, 0.0, 1.0);
    lin *= mix(1.0, beam, lines) * mix(1.0, 1.25, lines);
    // A faint aperture grille, once the pixels are big enough to hold it.
    float cell = mod(floor(v_uv.x * u_out.x / u_cell), 3.0);
    vec3 triad = 1.0 - min(abs(vec3(0.0, 1.0, 2.0) - cell), 1.0);
    float strength = clamp((scale.x - 2.0) / 2.0, 0.0, 1.0) * 0.22;
    lin *= mix(vec3(1.0 - strength), vec3(1.0), triad) / (1.0 - strength * 2.0 / 3.0);
    return sqrt(min(lin, vec3(1.0)));
}

vec3 lcd(vec2 p, vec2 scale) {
    vec3 c = fetch(crisp(p, scale));
    // Dark borders between the pixels, a window pixel wide: the two window
    // pixels either side share it, so a border is as dark wherever it falls.
    vec2 edge = (0.5 - abs(fract(p) - 0.5)) * scale;
    vec2 dark = max(1.0 - edge, vec2(0.0));
    float fade = clamp((min(scale.x, scale.y) - 1.5) / 1.5, 0.0, 1.0);
    return c * (1.0 - 0.4 * fade * max(dark.x, dark.y)) * mix(1.0, 1.06, fade);
}

void main() {
    vec2 uv = vec2(v_uv.x, mix(v_uv.y, 1.0 - v_uv.y, u_flip));
    vec2 p = uv * u_src;
    vec2 scale = max(u_out / u_src, vec2(1.0));
    vec3 c;
    if (u_mode == 1) {
        c = crt(p, scale);
    } else if (u_mode == 2) {
        c = lcd(p, scale);
    } else {
        c = fetch(crisp(p, scale));
    }
    o_color = vec4(c, 1.0);
}
";

/// What a draw needs to know about the picture and where it goes.
#[derive(Debug, Clone, Copy)]
pub(super) struct Job {
    pub(super) filter: Filter,
    pub(super) texture: glow::Texture,
    /// The picture's size and its texture's size.
    pub(super) src: (i32, i32),
    pub(super) tex: (i32, i32),
    /// Where the picture goes in the window (bottom-left origin).
    pub(super) rect: (i32, i32, i32, i32),
    /// The picture's first row is its top.
    pub(super) top_first: bool,
    /// Window pixels per cell of the CRT's mask (more on a sharper screen).
    pub(super) cell: f32,
}

/// The filter program and what it draws with.
pub(super) struct Program {
    handle: glow::Program,
    vertex_array: glow::VertexArray,
    uniforms: Uniforms,
}

struct Uniforms {
    picture: Option<glow::UniformLocation>,
    src: Option<glow::UniformLocation>,
    tex: Option<glow::UniformLocation>,
    out: Option<glow::UniformLocation>,
    flip: Option<glow::UniformLocation>,
    cell: Option<glow::UniformLocation>,
    mode: Option<glow::UniformLocation>,
}

impl std::fmt::Debug for Program {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Program").finish_non_exhaustive()
    }
}

impl Program {
    /// Builds the program in the current context.
    pub(super) fn new(gl: &glow::Context) -> Result<Self> {
        // SAFETY: the context is current; every name is created here and the
        // sources are plain text.
        unsafe {
            let program = gl.create_program().map_err(|e| anyhow!("{e}"))?;
            let built = (|| {
                for (kind, source) in [(glow::VERTEX_SHADER, VERTEX), (glow::FRAGMENT_SHADER, FRAGMENT)] {
                    let shader = gl.create_shader(kind).map_err(|e| anyhow!("{e}"))?;
                    gl.shader_source(shader, source);
                    gl.compile_shader(shader);
                    if !gl.get_shader_compile_status(shader) {
                        let log = gl.get_shader_info_log(shader);
                        gl.delete_shader(shader);
                        return Err(anyhow!("the filter's shader does not compile: {log}"));
                    }
                    gl.attach_shader(program, shader);
                    gl.delete_shader(shader);
                }
                gl.link_program(program);
                if gl.get_program_link_status(program) {
                    Ok(())
                } else {
                    Err(anyhow!(
                        "the filter's shader does not link: {}",
                        gl.get_program_info_log(program)
                    ))
                }
            })();
            if let Err(error) = built {
                gl.delete_program(program);
                return Err(error);
            }
            let vertex_array = match gl.create_vertex_array() {
                Ok(array) => array,
                Err(error) => {
                    gl.delete_program(program);
                    return Err(anyhow!("{error}"));
                }
            };
            let at = |name: &str| gl.get_uniform_location(program, name);
            let uniforms = Uniforms {
                picture: at("u_picture"),
                src: at("u_src"),
                tex: at("u_tex"),
                out: at("u_out"),
                flip: at("u_flip"),
                cell: at("u_cell"),
                mode: at("u_mode"),
            };
            Ok(Self {
                handle: program,
                vertex_array,
                uniforms,
            })
        }
    }

    /// Draws the picture filtered into the window's framebuffer.
    pub(super) fn draw(&self, gl: &glow::Context, job: &Job) {
        let mode = match job.filter {
            Filter::Crt => CRT,
            Filter::Lcd => LCD,
            Filter::Smooth | Filter::Original => SMOOTH,
        };
        #[allow(clippy::cast_precision_loss)] // picture sizes are far below 2^24
        let size = |(w, h): (i32, i32)| (w as f32, h as f32);
        let (left, bottom, width, height) = job.rect;
        let (src, tex, out) = (size(job.src), size(job.tex), size((width, height)));
        let uniforms = &self.uniforms;
        // SAFETY: the context is current; the names are this module's own or
        // the picture's texture, and the state is put back by the caller.
        unsafe {
            let unit = active_unit(gl);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::BLEND);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::STENCIL_TEST);
            gl.color_mask(true, true, true, true);
            gl.use_program(Some(self.handle));
            gl.bind_vertex_array(Some(self.vertex_array));
            gl.bind_texture(glow::TEXTURE_2D, Some(job.texture));
            for parameter in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, parameter, glow::LINEAR.cast_signed());
            }
            for parameter in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, parameter, glow::CLAMP_TO_EDGE.cast_signed());
            }
            gl.uniform_1_i32(uniforms.picture.as_ref(), i32::try_from(unit).unwrap_or(0));
            gl.uniform_2_f32(uniforms.src.as_ref(), src.0, src.1);
            gl.uniform_2_f32(uniforms.tex.as_ref(), tex.0, tex.1);
            gl.uniform_2_f32(uniforms.out.as_ref(), out.0, out.1);
            gl.uniform_1_f32(uniforms.flip.as_ref(), if job.top_first { 1.0 } else { 0.0 });
            gl.uniform_1_f32(uniforms.cell.as_ref(), job.cell);
            gl.uniform_1_i32(uniforms.mode.as_ref(), mode);
            gl.viewport(left, bottom, width, height);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
    }
}

/// The texture unit in use (the one the core left active).
fn active_unit(gl: &glow::Context) -> u32 {
    // SAFETY: the context is current.
    let raw = unsafe { gl.get_parameter_i32(glow::ACTIVE_TEXTURE) };
    raw.cast_unsigned().saturating_sub(glow::TEXTURE0)
}

#[allow(clippy::struct_excessive_bools)] // one flag per piece of GL state
/// The state [`Program::draw`] changes besides what `gl.rs` already puts
/// back, as the core left it.
pub(super) struct Saved {
    program: i32,
    vertex_array: i32,
    sampler: Option<i32>,
    depth_test: bool,
    blend: bool,
    cull_face: bool,
    stencil_test: bool,
    color_mask: [bool; 4],
}

impl Saved {
    pub(super) fn capture(gl: &glow::Context) -> Self {
        // SAFETY: the context is current.
        unsafe {
            let color_mask = gl.get_parameter_bool_array(glow::COLOR_WRITEMASK);
            // Sampler objects came with OpenGL 3.3.
            let version = gl.version();
            let sampler = ((version.major, version.minor) >= (3, 3))
                .then(|| gl.get_parameter_i32(glow::SAMPLER_BINDING));
            Self {
                program: gl.get_parameter_i32(glow::CURRENT_PROGRAM),
                vertex_array: gl.get_parameter_i32(glow::VERTEX_ARRAY_BINDING),
                sampler,
                depth_test: gl.is_enabled(glow::DEPTH_TEST),
                blend: gl.is_enabled(glow::BLEND),
                cull_face: gl.is_enabled(glow::CULL_FACE),
                stencil_test: gl.is_enabled(glow::STENCIL_TEST),
                color_mask,
            }
        }
    }

    /// Takes a sampler object (if the core left one) off the texture unit in
    /// use, so the picture's own filtering applies.
    pub(super) fn free_unit(&self, gl: &glow::Context) {
        if self.sampler.is_some() {
            // SAFETY: the context is current.
            unsafe {
                gl.bind_sampler(active_unit(gl), None);
            }
        }
    }

    pub(super) fn restore(&self, gl: &glow::Context) {
        let name = |raw: i32| u32::try_from(raw).ok().and_then(std::num::NonZeroU32::new);
        let enable = |capability: u32, on: bool| {
            // SAFETY: the context is current.
            unsafe {
                if on {
                    gl.enable(capability);
                } else {
                    gl.disable(capability);
                }
            }
        };
        // SAFETY: the context is current; the names were bound before.
        unsafe {
            gl.use_program(name(self.program).map(glow::NativeProgram));
            gl.bind_vertex_array(name(self.vertex_array).map(glow::NativeVertexArray));
            if let Some(sampler) = self.sampler {
                gl.bind_sampler(active_unit(gl), name(sampler).map(glow::NativeSampler));
            }
            let [red, green, blue, alpha] = self.color_mask;
            gl.color_mask(red, green, blue, alpha);
        }
        enable(glow::DEPTH_TEST, self.depth_test);
        enable(glow::BLEND, self.blend);
        enable(glow::CULL_FACE, self.cull_face);
        enable(glow::STENCIL_TEST, self.stencil_test);
    }
}
