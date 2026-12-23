// Generates Rust bindings of the parts of nvEncodeAPI.h (NVENC API 11.1)
// that Overlan Play uses, and checks their layout against the C compiler.
//
// usage (from a Visual Studio developer prompt, `cl` on the path):
//   node gen-nvenc.js <nvEncodeAPI.h of nv-codec-headers branch sdk/11.1> <out.rs>
// The output is src/share/encoder/nvenc_sys.rs. Scratch files go next to this script.
const fs = require('fs');
const cp = require('child_process');
const path = require('path');

const [, , headerPath, outPath] = process.argv;
let text = fs.readFileSync(headerPath, 'utf8');
text = text.replace(/\/\*[\s\S]*?\*\//g, ' ').replace(/\/\/[^\n]*/g, ' ');

// ---- what to generate ----
const ROOTS = [
  'NV_ENCODE_API_FUNCTION_LIST', 'NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS', 'NV_ENC_PRESET_CONFIG',
  'NV_ENC_INITIALIZE_PARAMS', 'NV_ENC_RECONFIGURE_PARAMS', 'NV_ENC_REGISTER_RESOURCE',
  'NV_ENC_MAP_INPUT_RESOURCE', 'NV_ENC_CREATE_BITSTREAM_BUFFER', 'NV_ENC_PIC_PARAMS',
  'NV_ENC_LOCK_BITSTREAM', 'NV_ENC_CAPS_PARAM', 'NV_ENC_SEQUENCE_PARAM_PAYLOAD',
];
const CONSTS = [
  /^NV_ENC_(SUCCESS|ERR_.*|NEED_MORE_INPUT)$/,
  /^NV_ENC_DEVICE_TYPE_DIRECTX$/,
  /^NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX$/,
  /^NV_ENC_BUFFER_FORMAT_(NV12|ARGB|UNDEFINED)$/,
  /^NV_ENC_INPUT_IMAGE$/,
  /^NV_ENC_PARAMS_RC_(CBR|VBR|CONSTQP)$/,
  /^NV_ENC_MULTI_PASS_DISABLED$/,
  /^NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY$/,
  /^NV_ENC_PIC_STRUCT_FRAME$/,
  /^NV_ENC_PIC_TYPE_(IDR|I|P|UNKNOWN)$/,
  /^NV_ENC_PIC_FLAG_(FORCEINTRA|FORCEIDR|OUTPUT_SPSPPS|EOS)$/,
  /^NV_ENC_H264_ENTROPY_CODING_MODE_(CAVLC|AUTOSELECT)$/,
  /^NV_ENC_H264_ADAPTIVE_TRANSFORM_(DISABLE|AUTOSELECT)$/,
  /^NV_ENC_LEVEL_AUTOSELECT$/,
  /^NV_ENC_TIER_HEVC_MAIN$/,
  /^NV_ENC_NUM_REF_FRAMES_1$/,
  /^NV_ENC_CAPS_(SUPPORT_.*|WIDTH_MAX|HEIGHT_MAX|NUM_MAX_LTR_FRAMES|SUPPORT_LTR.*)$/,
  /^NV_ENC_MEMORY_HEAP_AUTOSELECT$/,
  /^NV_ENC_H264_PROFILE_(BASELINE|CONSTRAINED_BASELINE)_GUID$/,
  /^NV_ENC_(CODEC_H264|CODEC_HEVC|HEVC_PROFILE_MAIN|CODEC_PROFILE_AUTOSELECT|PRESET_P[1-3])_GUID$/,
  /^NV_ENC_H264_PROFILE_BASELINE_GUID$/,
  /^NVENC_INFINITE_GOPLENGTH$/,
  /^NVENCAPI_VERSION$/,
  /^NV_ENC_[A-Z0-9_]+_VER$/, /^NV_ENCODE_API_FUNCTION_LIST_VER$/,
];

// ---- parse ----
const typedefs = {};      // name -> target text (pointers etc.)
const enums = {};         // enum name -> [[const, value]]
const consts = {};        // const name -> value (number)
const structs = {};       // name -> {kind, fields:[...]}
const guids = {};         // name -> [..]

// plain typedefs
for (const m of text.matchAll(/typedef\s+(void\s*\*|[A-Za-z_0-9]+)\s+([A-Za-z_0-9]+)\s*;/g)) typedefs[m[2]] = m[1].replace(/\s+/g, '');

// enums
for (const m of text.matchAll(/typedef\s+enum\s+(?:_?[A-Za-z_0-9]+)?\s*\{([\s\S]*?)\}\s*([A-Za-z_0-9]+)\s*;/g)) {
  const list = [];
  let next = 0;
  for (let item of m[1].split(',')) {
    item = item.trim();
    if (!item) continue;
    const mm = item.match(/^([A-Za-z_0-9]+)\s*(?:=\s*(.+))?$/);
    if (!mm) continue;
    let value = next;
    if (mm[2]) value = evalConst(mm[2]);
    list.push([mm[1], value]);
    consts[mm[1]] = value;
    next = value + 1;
  }
  enums[m[2]] = list;
  typedefs[m[2]] = 'enum';
}

function evalConst(expr) {
  expr = expr.trim();
  const scope = new Proxy({}, { get: (_, k) => { if (k in consts) return consts[k]; throw new Error('unknown ' + String(k)); } });
  // NVENCAPI_STRUCT_VERSION(ver) macro
  const code = expr.replace(/NVENCAPI_STRUCT_VERSION\(/g, 'SV(').replace(/\b(0x[0-9a-fA-F]+|\d+)u\b/g, '$1').replace(/\(uint32_t\)/g, '');
  const SV = (v) => ((consts.NVENCAPI_VERSION | (v << 16) | (0x7 << 28)) >>> 0);
  const fn = new Function('SV', 'S', `with(S){ return (${code}); }`);
  return fn(SV, scope) >>> 0;
}

// numeric #defines
consts.NVENCAPI_MAJOR_VERSION = +text.match(/#define NVENCAPI_MAJOR_VERSION\s+(\d+)/)[1];
consts.NVENCAPI_MINOR_VERSION = +text.match(/#define NVENCAPI_MINOR_VERSION\s+(\d+)/)[1];
consts.NVENCAPI_VERSION = (consts.NVENCAPI_MAJOR_VERSION | (consts.NVENCAPI_MINOR_VERSION << 24)) >>> 0;
for (const m of text.matchAll(/#define\s+([A-Z0-9_]+)\s+(\(?NVENCAPI_STRUCT_VERSION\([^\n]*|0x[0-9a-fA-F]+u?|\d+)\s*\n/g)) {
  try { consts[m[1]] = evalConst(m[2]); } catch (e) { /* not a plain number */ }
}

// GUIDs
for (const m of text.matchAll(/static\s+const\s+GUID\s+([A-Z0-9_a-z]+)\s*=\s*\{\s*(0x[0-9a-fA-F]+)\s*,\s*(0x[0-9a-fA-F]+)\s*,\s*(0x[0-9a-fA-F]+)\s*,\s*\{([^}]*)\}\s*\}/g)) {
  guids[m[1]] = [m[2], m[3], m[4], m[5].split(',').map((s) => s.trim())];
}

// structs and unions
const bodyRe = /typedef\s+(struct|union)\s+(?:_?[A-Za-z_0-9]+)?\s*\{([^{}]*(?:\{[^{}]*\}[^{}]*)*)\}\s*([A-Za-z_0-9]+)\s*;/g;
for (const m of text.matchAll(bodyRe)) {
  const [, kind, body, name] = m;
  const fields = [];
  for (let decl of body.split(';')) {
    decl = decl.trim().replace(/\s+/g, ' ');
    if (!decl) continue;
    let mm;
    if ((mm = decl.match(/^(.+?)\s*:\s*(\d+)$/))) {
      const nm = mm[1].match(/^(.*?)([A-Za-z_0-9]+)$/);
      fields.push({ bit: +mm[2], type: nm[1].trim(), name: nm[2] });
    } else if ((mm = decl.match(/^(.+?)\s+\*?\s*([A-Za-z_0-9]+)\s*\[\s*([^\]]+)\s*\]$/))) {
      fields.push({ type: mm[1].trim() + (decl.includes('*') && !mm[1].includes('*') ? '*' : ''), name: mm[2], count: evalConst(mm[3]) });
    } else if ((mm = decl.match(/^(.+?)\s*(\*?)\s*([A-Za-z_0-9]+)$/))) {
      fields.push({ type: mm[1].trim() + mm[2], name: mm[3] });
    } else {
      throw new Error(`cannot parse '${decl}' in ${name}`);
    }
  }
  structs[name] = { kind, fields };
}
// function pointer typedefs (for the function list)
const fnTypes = new Set([...text.matchAll(/typedef\s+[^;(]*\(\s*NVENCAPI\s*\*\s*([A-Za-z_0-9]+)\s*\)/g)].map((m) => m[1]));

// ---- types ----
const prim = { uint8_t: 'u8', int8_t: 'i8', uint16_t: 'u16', int16_t: 'i16', uint32_t: 'u32', int32_t: 'i32', uint64_t: 'u64', int64_t: 'i64', float: 'f32', GUID: 'Guid', NvEncodeAPIVersion: 'u32' };
function rustType(t) {
  t = t.replace(/\bconst\b/g, '').replace(/\s+/g, ' ').trim();
  if (t.endsWith('*')) return '*mut c_void';
  if (fnTypes.has(t)) return '*const c_void';
  if (prim[t]) return prim[t];
  if (t === 'NVENCSTATUS') return 'u32';
  if (typedefs[t] === 'enum') return 'u32';
  if (typedefs[t] === 'void*') return '*mut c_void';
  if (typedefs[t] && prim[typedefs[t]]) return prim[typedefs[t]];
  if (structs[t]) return t;
  if (typedefs[t] && structs[typedefs[t]]) return typedefs[t];
  throw new Error('unknown type ' + t);
}

// closure of the roots
const needed = new Set();
function need(name) {
  if (typedefs[name] && structs[typedefs[name]]) name = typedefs[name];
  if (needed.has(name) || !structs[name]) return;
  needed.add(name);
  for (const f of structs[name].fields) {
    const t = f.type.replace(/\bconst\b/g, '').trim();
    if (!t.endsWith('*')) need(t);
  }
}
ROOTS.forEach(need);

// ---- emit ----
const out = [];
out.push(`//! Bindings of NVIDIA's NVENC API ${consts.NVENCAPI_MAJOR_VERSION}.${consts.NVENCAPI_MINOR_VERSION} (\`nvEncodeAPI.h\`, MIT licence), the parts Overlan Play uses.`);
out.push('//!');
out.push('//! Generated by `tools/gen-nvenc.js` from the header of the FFmpeg project\'s `nv-codec-headers`');
out.push('//! (branch `sdk/11.1`); layouts are checked against the C compiler (`layouts` test). Not edited by hand.');
out.push('');
out.push('#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, dead_code, clippy::all, clippy::pedantic, clippy::nursery, missing_docs, unreachable_pub)]');
out.push('#![allow(unsafe_code)]');
out.push('');
out.push('use std::ffi::c_void;');
out.push('');
out.push('/// `GUID`.');
out.push('#[repr(C)]');
out.push('#[derive(Clone, Copy, Debug, PartialEq, Eq)]');
out.push('pub struct Guid {');
out.push('    pub data1: u32,');
out.push('    pub data2: u16,');
out.push('    pub data3: u16,');
out.push('    pub data4: [u8; 8],');
out.push('}');
out.push('');

const order = [];
const seen = new Set();
function visit(name) {
  if (typedefs[name] && structs[typedefs[name]]) name = typedefs[name];
  if (seen.has(name) || !needed.has(name)) return;
  seen.add(name);
  for (const f of structs[name].fields) {
    const t = f.type.replace(/\bconst\b/g, '').trim();
    if (!t.endsWith('*')) visit(t);
  }
  order.push(name);
}
[...needed].forEach(visit);

const bitConsts = [];
const bitChecks = [];
for (const name of order) {
  const s = structs[name];
  out.push('#[repr(C)]');
  out.push('#[derive(Clone, Copy)]');
  out.push(`pub ${s.kind} ${name} {`);
  let group = 0; let used = 0; let groupFields = [];
  const flush = () => { if (used > 0) { used = 0; groupFields = []; } };
  for (const f of s.fields) {
    if (f.bit !== undefined) {
      if (used === 0 || used + f.bit > 32) {
        group += 1; used = 0;
        out.push(`    pub bits${group}: u32,`);
      }
      bitConsts.push(`pub const ${name}_${f.name}: (u32, u32) = (${used}, ${f.bit}); // ${name}.bits${group}`);
      bitChecks.push({ name, field: f.name, group, shift: used, width: f.bit });
      used += f.bit;
      continue;
    }
    used = 0;
    const rt = rustType(f.type);
    out.push(f.count ? `    pub ${f.name}: [${rt}; ${f.count}],` : `    pub ${f.name}: ${rt},`);
  }
  out.push('}');
  out.push(`impl Default for ${name} {`);
  out.push('    fn default() -> Self {');
  out.push('        // SAFETY: every field is a number, a pointer or an array of them: all zeros is valid.');
  out.push('        unsafe { std::mem::zeroed() }');
  out.push('    }');
  out.push('}');
  out.push('');
}
out.push('/// Where a bit field sits in its group: (shift, width).');
out.push(...bitConsts);
out.push('');


const emitted = new Set();
for (const re of CONSTS) {
  for (const [name, value] of Object.entries(consts)) {
    if (re.test(name) && !emitted.has(name) && !structs[name]) { emitted.add(name); out.push('pub const ' + name + ': u32 = ' + value + ';'); }
  }
}
out.push('');
for (const re of CONSTS) {
  for (const [name, g] of Object.entries(guids)) {
    if (re.test(name) && !emitted.has(name)) {
      emitted.add(name);
      out.push('pub const ' + name + ': Guid = Guid { data1: ' + g[0] + ', data2: ' + g[1] + ', data3: ' + g[2] + ', data4: [' + g[3].join(', ') + '] };');
    }
  }
}
out.push('');

// ---- layouts from the C compiler ----
const lines = ['#include <stdio.h>', '#include <string.h>', '#include <stddef.h>', '#include <stdint.h>', '#include <windows.h>', '#include "' + headerPath.replace(/\\/g, '/') + '"', 'int main(){'];
const sizeOf = [];
for (const name of order) {
  lines.push('printf("S %s %zu\\n", "' + name + '", sizeof(' + name + '));');
  for (const f of structs[name].fields) {
    if (f.bit !== undefined) continue;
    lines.push('printf("O %s %s %zu\\n", "' + name + '", "' + f.name + '", offsetof(' + name + ', ' + f.name + '));');
  }
}
for (const b of bitChecks) {
  lines.push('{ ' + b.name + ' s; unsigned char* p=(unsigned char*)&s; memset(&s,0,sizeof s); s.' + b.field + ' = ' + ((2 ** b.width) - 1) + '; int low=-1,cnt=0; for(size_t i=0;i<sizeof s*8;i++){ if(p[i/8]>>(i%8)&1){ if(low<0) low=(int)i; cnt++; } } printf("B %s %s %d %d\\n","' + b.name + '","' + b.field + '",low,cnt); }');
}
lines.push('return 0;}');
const dir = path.dirname(outPath);
const cfile = path.join(path.dirname(process.argv[1]), 'nvlayout.c');
fs.writeFileSync(cfile, lines.join('\n'));
const work = path.dirname(process.argv[1]);
cp.execSync('cl /nologo nvlayout.c', { cwd: work, stdio: 'pipe' });
const bitLines = [];
const name_ = (b) => b.name + '_' + b.field;
const ran = cp.execSync(path.join(work, 'nvlayout.exe'), { cwd: work }).toString().split(/\r?\n/).filter(Boolean);
out.push('#[cfg(all(test, windows))]');
out.push('mod layouts {');
out.push('    use super::*;');
out.push('    use std::mem::{offset_of, size_of};');
out.push('');
out.push('    /// Sizes and field offsets, as the C compiler lays out the header.');
out.push('    #[test]');
out.push('    fn layouts_match_the_header() {');
for (const l of ran) {
  const p = l.split(' ');
  if (p[0] === 'B') { const b = bitChecks.find((x) => x.name === p[1] && x.field === p[2]); bitLines.push('        assert_eq!((offset_of!(' + b.name + ', bits' + b.group + ') * 8) as u32 + ' + name_(b) + '.0, ' + p[3] + ', "' + b.name + '.' + b.field + ' position");'); bitLines.push('        assert_eq!(' + name_(b) + '.1, ' + p[4] + ', "' + b.name + '.' + b.field + ' width");'); continue; }
  if (p[0] === 'S') out.push('        assert_eq!(size_of::<' + p[1] + '>(), ' + p[2] + ', "' + p[1] + '");');
  else out.push('        assert_eq!(offset_of!(' + p[1] + ', ' + p[2] + '), ' + p[3] + ', "' + p[1] + '.' + p[2] + '");');
}
for (const l of bitLines) out.push(l);
out.push('    }');
out.push('}');
fs.writeFileSync(outPath, out.join('\n') + '\n');
console.log('wrote ' + outPath + ': ' + order.length + ' structs');
