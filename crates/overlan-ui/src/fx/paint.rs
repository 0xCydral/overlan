//! Draws the effects on the GPU: one kind of primitive, four small shaders.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use iced::widget::shader::{Pipeline, Primitive, Viewport};
use iced::{Color, Point, Rectangle};
use iced_wgpu::wgpu;

use super::Health;

/// What a [`Paint`] draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Light over the top of the sheet.
    Ambient,
    /// A pulse on the line in use.
    Pulse,
    /// Light on the edge of a plane.
    Edge,
    /// A face whose colors drift.
    Face,
}

impl Kind {
    const ALL: [Self; 4] = [Self::Ambient, Self::Pulse, Self::Edge, Self::Face];

    /// The source of its fragment shader, to follow [`COMMON`].
    const fn source(self) -> &'static str {
        match self {
            Self::Ambient => include_str!("ambient.wgsl"),
            Self::Pulse => include_str!("pulse.wgsl"),
            Self::Edge => include_str!("edge.wgsl"),
            Self::Face => include_str!("face.wgsl"),
        }
    }
}

/// What the shaders share.
const COMMON: &str = include_str!("common.wgsl");

/// How many numbers a patch has: seven groups of four, as in [`COMMON`].
const NUMBERS: usize = 28;
/// Bytes of a patch.
const BYTES: usize = NUMBERS * 4;
/// The most patches in one frame; the ones over it are left out. A window
/// has a few dozen at most.
const PATCHES: u32 = 128;
/// The slot of a patch that is not drawn.
const NOWHERE: u32 = u32::MAX;

/// One patch of an effect. Lengths are logical pixels.
#[derive(Debug)]
pub(crate) struct Paint {
    pub(crate) kind: Kind,
    /// The plane, face or line it belongs to, from the corner of the patch.
    pub(crate) body: Rectangle,
    /// Corner radius of the body.
    pub(crate) radius: f32,
    /// Three colors, each with a number (see the shader).
    pub(crate) colors: [(Color, f32); 3],
    /// Positions (see the shader). Lengths from the corner of the patch for
    /// [`Kind::Pulse`] and [`Kind::Edge`], parts of the body for
    /// [`Kind::Face`].
    pub(crate) points: [f32; 4],
    /// One more number (see the shader).
    pub(crate) extra: f32,
    /// Where its numbers are in the buffer, once prepared.
    pub(crate) slot: Slot,
}

/// The place of a patch in the buffer of the [`Painter`].
#[derive(Debug)]
pub(crate) struct Slot(AtomicU32);

impl Default for Slot {
    fn default() -> Self {
        Self(AtomicU32::new(NOWHERE))
    }
}

impl Paint {
    /// The numbers the shader reads, for a patch at `place` (logical) on a
    /// screen with `scale` physical pixels in a logical one.
    fn numbers(&self, place: &Rectangle, scale: f32) -> [f32; NUMBERS] {
        let body = self.body + iced::Vector::new(place.x, place.y);
        // On whole pixels, exactly where iced puts the quad of the plane.
        let snap = |v: f32| (v * scale + 0.001).round();
        let (left, top) = (snap(body.x), snap(body.y));
        let (right, bottom) = (snap(body.x + body.width), snap(body.y + body.height));
        let [first, second, third] = self
            .colors
            .map(|(color, number)| [color.r, color.g, color.b, number]);
        let at = Point::new(place.x * scale, place.y * scale);
        let [a, b, c, d] = self.points;
        let points = match self.kind {
            Kind::Ambient | Kind::Face => self.points,
            Kind::Pulse => [a * scale, b, c * scale, d],
            Kind::Edge => [at.x + a * scale, at.y + b * scale, c * scale, d],
        };
        let groups = [
            [at.x, at.y, place.width * scale, place.height * scale],
            [left, top, right - left, bottom - top],
            first,
            second,
            third,
            points,
            [self.radius * scale, scale, self.extra, 0.0],
        ];
        let mut numbers = [0.0; NUMBERS];
        for (slot, number) in numbers.iter_mut().zip(groups.into_iter().flatten()) {
            *slot = number;
        }
        numbers
    }
}

impl Primitive for Paint {
    type Pipeline = Painter;

    fn prepare(
        &self,
        painter: &mut Painter,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        let slot = painter.put(queue, &self.numbers(bounds, viewport.scale_factor()));
        self.slot.0.store(slot.unwrap_or(NOWHERE), Ordering::Relaxed);
    }

    fn draw(&self, painter: &Painter, pass: &mut wgpu::RenderPass<'_>) -> bool {
        painter.draw(self.kind, self.slot.0.load(Ordering::Relaxed), pass);
        // Always done: there is no second way to draw it.
        true
    }
}

/// The GPU side: the shaders and a buffer with the numbers of the patches
/// of a frame. It draws nothing when it could not be built or once the
/// device is lost.
pub(crate) struct Painter {
    built: Option<Built>,
    health: Arc<Health>,
    /// Patches put in the buffer in this frame.
    used: u32,
}

struct Built {
    pipelines: [wgpu::RenderPipeline; 4],
    group: wgpu::BindGroup,
    buffer: wgpu::Buffer,
    /// Bytes from one patch to the next.
    stride: u32,
}

impl Painter {
    fn with(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        health: Arc<Health>,
        source: impl Fn(Kind) -> String,
    ) -> Self {
        let watch = Arc::clone(&health);
        device.set_device_lost_callback(move |reason, message| {
            watch.fail(&format!("the graphics device was lost ({reason:?}): {message}"));
        });
        let built = match build(device, format, source) {
            Ok(built) => Some(built),
            Err(error) => {
                health.fail(&error);
                None
            }
        };
        Self {
            built,
            health,
            used: 0,
        }
    }

    /// Puts the numbers of one patch in the buffer and returns its slot.
    fn put(&mut self, queue: &wgpu::Queue, numbers: &[f32; NUMBERS]) -> Option<u32> {
        let built = self.built.as_ref().filter(|_| self.health.good())?;
        let slot = self.used;
        if slot >= PATCHES {
            return None;
        }
        self.used += 1;
        let mut bytes = [0; BYTES];
        for (to, number) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(numbers) {
            *to = number.to_ne_bytes();
        }
        queue.write_buffer(&built.buffer, u64::from(slot * built.stride), &bytes);
        Some(slot)
    }

    fn draw(&self, kind: Kind, slot: u32, pass: &mut wgpu::RenderPass<'_>) {
        let Some(built) = &self.built else { return };
        if slot == NOWHERE || !self.health.good() {
            return;
        }
        pass.set_pipeline(&built.pipelines[kind as usize]);
        pass.set_bind_group(0, &built.group, &[slot * built.stride]);
        pass.draw(0..3, 0..1);
    }
}

impl Pipeline for Painter {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        Self::with(device, format, super::health(), |kind| {
            format!("{COMMON}\n{}", kind.source())
        })
    }

    fn trim(&mut self) {
        self.used = 0;
    }
}

/// Runs `work` and returns the first error the GPU driver or the
/// validation report about it. Without this an error would end the program.
fn guarded<T>(device: &wgpu::Device, work: impl FnOnce() -> T) -> Result<T, String> {
    const FILTERS: [wgpu::ErrorFilter; 3] = [
        wgpu::ErrorFilter::Validation,
        wgpu::ErrorFilter::Internal,
        wgpu::ErrorFilter::OutOfMemory,
    ];
    for filter in FILTERS {
        device.push_error_scope(filter);
    }
    let done = work();
    let mut failed = None;
    for _ in FILTERS {
        // On the desktop the answer is ready at once.
        let mut answer = std::pin::pin!(device.pop_error_scope());
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        if let std::task::Poll::Ready(Some(error)) = answer.as_mut().poll(&mut context) {
            failed.get_or_insert(error.to_string());
        }
    }
    failed.map_or(Ok(done), Err)
}

fn build(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    source: impl Fn(Kind) -> String,
) -> Result<Built, String> {
    guarded(device, || {
        let size = wgpu::BufferSize::new(BYTES as u64);
        #[allow(clippy::cast_possible_truncation)]
        let stride = (BYTES as u32).next_multiple_of(device.limits().min_uniform_buffer_offset_alignment);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("overlan effects"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: size,
                },
                count: None,
            }],
        });
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("overlan effects"),
            size: u64::from(stride * PATCHES),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("overlan effects"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buffer,
                    offset: 0,
                    size,
                }),
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("overlan effects"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipelines = Kind::ALL.map(|kind| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("overlan effects"),
                source: wgpu::ShaderSource::Wgsl(source(kind).into()),
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("overlan effects"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vertex"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fragment"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        });
        Built {
            pipelines,
            group,
            buffer,
            stride,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::naga;

    /// A device of this PC, if it has a GPU.
    fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            ..wgpu::InstanceDescriptor::default()
        });
        futures::executor::block_on(async {
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions::default())
                .await
                .ok()?;
            adapter
                .request_device(&wgpu::DeviceDescriptor {
                    required_features: adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
                    ..wgpu::DeviceDescriptor::default()
                })
                .await
                .ok()
        })
    }

    #[test]
    fn every_shader_is_valid() {
        for kind in Kind::ALL {
            let source = format!("{COMMON}\n{}", kind.source());
            let module = naga::front::wgsl::parse_str(&source)
                .unwrap_or_else(|error| panic!("{kind:?}: {}", error.emit_to_string(&source)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::empty(),
            )
            .validate(&module)
            .unwrap_or_else(|error| panic!("{kind:?}: {error:?}"));
        }
    }

    #[test]
    fn a_shader_that_does_not_build_turns_the_effects_off() {
        let Some((device, queue)) = device() else { return };
        let health = Arc::new(Health::default());
        let mut painter = Painter::with(
            &device,
            wgpu::TextureFormat::Rgba8Unorm,
            Arc::clone(&health),
            |kind| match kind {
                Kind::Face => "this is no shader".to_owned(),
                _ => format!("{COMMON}\n{}", kind.source()),
            },
        );
        assert!(!health.good());
        assert_eq!(painter.put(&queue, &[0.0; NUMBERS]), None);
    }

    #[test]
    fn a_lost_device_turns_the_effects_off() {
        let Some((device, queue)) = device() else { return };
        let health = Arc::new(Health::default());
        let mut painter = Painter::with(
            &device,
            wgpu::TextureFormat::Rgba8Unorm,
            Arc::clone(&health),
            |kind| format!("{COMMON}\n{}", kind.source()),
        );
        assert!(health.good());
        assert_eq!(painter.put(&queue, &[0.0; NUMBERS]), Some(0));
        device.destroy();
        let _ = device.poll(wgpu::PollType::Poll);
        assert!(!health.good());
        assert_eq!(painter.put(&queue, &[0.0; NUMBERS]), None);
    }

    #[test]
    fn a_frame_with_too_many_patches_leaves_the_rest_out() {
        let Some((device, queue)) = device() else { return };
        let mut painter = Painter::with(
            &device,
            wgpu::TextureFormat::Rgba8Unorm,
            Arc::new(Health::default()),
            |kind| format!("{COMMON}\n{}", kind.source()),
        );
        for slot in 0..PATCHES {
            assert_eq!(painter.put(&queue, &[0.0; NUMBERS]), Some(slot));
        }
        assert_eq!(painter.put(&queue, &[0.0; NUMBERS]), None);
        painter.trim();
        assert_eq!(painter.put(&queue, &[0.0; NUMBERS]), Some(0));
    }

    /// What is drawn, and its place, body and points in physical pixels.
    type Sample = (Kind, [f32; 4], [f32; 4], [f32; 4]);

    /// The patches of the busiest page in a window of 2560x1440: the light,
    /// two edges, the pulse and a dozen faces.
    fn busy() -> Vec<Sample> {
        let mut patches = vec![
            (
                Kind::Ambient,
                [248.0, 8.0, 2304.0, 300.0],
                [248.0, 8.0, 2304.0, 1424.0],
                [0.0; 4],
            ),
            (
                Kind::Pulse,
                [1700.0, 400.0, 700.0, 24.0],
                [1700.0, 400.0, 700.0, 24.0],
                [300.0, 1.0, 80.0, 0.0],
            ),
        ];
        for body in [[1500.0, 14.0, 1046.0, 1400.0], [1520.0, 300.0, 1006.0, 500.0]] {
            patches.push((
                Kind::Edge,
                [1520.0, 200.0, 360.0, 360.0],
                body,
                [1700.0, 380.0, 180.0, 0.0],
            ));
        }
        for index in 0_u8..12 {
            let place = [300.0, 200.0 + 60.0 * f32::from(index), 54.0, 54.0];
            patches.push((Kind::Face, place, place, [0.24, 0.16, 0.86, 0.92]));
        }
        patches
    }

    #[test]
    #[ignore = "times the GPU"]
    #[allow(clippy::print_stdout, clippy::cast_precision_loss)]
    fn effects_gpu_cost() {
        /// The same frame this many times over, as one is too short to time.
        const TIMES: u32 = 40;
        let Some((device, queue)) = device() else { return };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut painter = Painter::with(&device, format, Arc::new(Health::default()), |kind| {
            format!("{COMMON}\n{}", kind.source())
        });
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 2560,
                height: 1440,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let target = target.create_view(&wgpu::TextureViewDescriptor::default());
        let queries = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: None,
            ty: wgpu::QueryType::Timestamp,
            count: 2,
        });
        let buffer = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 16,
                usage,
                mapped_at_creation: false,
            })
        };
        let resolved = buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC);
        let mut times: Vec<f64> = (0..200)
            .map(|_| {
                let patches: Vec<_> = busy()
                    .into_iter()
                    .map(|(kind, place, body, points)| {
                        let mut numbers = [0.0; NUMBERS];
                        let groups = [
                            place,
                            body,
                            [0.6; 4],
                            [0.4; 4],
                            [0.2; 4],
                            points,
                            [12.0, 1.0, 1.0, 0.0],
                        ];
                        for (slot, number) in numbers.iter_mut().zip(groups.into_iter().flatten()) {
                            *slot = number;
                        }
                        (kind, place, painter.put(&queue, &numbers).unwrap_or(NOWHERE))
                    })
                    .collect();
                painter.trim();
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations::default(),
                    })],
                    timestamp_writes: Some(wgpu::RenderPassTimestampWrites {
                        query_set: &queries,
                        beginning_of_pass_write_index: Some(0),
                        end_of_pass_write_index: Some(1),
                    }),
                    ..wgpu::RenderPassDescriptor::default()
                });
                for _ in 0..TIMES {
                    for &(kind, [x, y, width, height], slot) in &patches {
                        pass.set_viewport(x, y, width, height, 0.0, 1.0);
                        painter.draw(kind, slot, &mut pass);
                    }
                }
                drop(pass);
                let read = buffer(wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ);
                encoder.resolve_query_set(&queries, 0..2, &resolved, 0);
                encoder.copy_buffer_to_buffer(&resolved, 0, &read, 0, 16);
                queue.submit([encoder.finish()]);
                read.slice(..).map_async(wgpu::MapMode::Read, |_| {});
                let _ = device.poll(wgpu::PollType::wait_indefinitely());
                let bytes = read.slice(..).get_mapped_range();
                let ticks = bytes.as_chunks::<8>().0;
                let ticks = u64::from_ne_bytes(ticks[1]) - u64::from_ne_bytes(ticks[0]);
                ticks as f64 * f64::from(queue.get_timestamp_period()) / 1e6 / f64::from(TIMES)
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!(
            "all effects, 2560x1440: {:.4} ms of GPU in a frame (middle), {:.4} (slow end)",
            times[100], times[190]
        );
    }
}
