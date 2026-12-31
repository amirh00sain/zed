//! GPU presentation/compositing for the Rust UI (v10).
//!
//! v9 rasterised the whole frame on the CPU every frame and copied it
//! into the ANativeWindow buffer; on Carter's Redmi Note 13 that was
//! still visibly laggy. v10 keeps the exact same software rasteriser
//! for *scene layers* (so the approved look is pixel-identical), but:
//!
//! - layers are rasterised only when their visual key changes
//!   (idle/ambient frames, the page under the Telegram card, the page
//!   under search, and the TabReveal old page are cached textures);
//! - per-frame compositing is GPU work: upscale + sharpen, the
//!   TabReveal wave (circular clip, old-page push + blur + scale +
//!   fade, rim glass edge, accent ring), the Telegram backdrop blur,
//!   and the search slide are fragment-shader effects over cached
//!   textures, not full-screen CPU passes;
//! - scene layers rasterise at the width `pacing::scene_w` picks
//!   (v11: full device width settled/ambient, so the cached frame
//!   is pixel-sharp; 810px on a 1080px phone while actively
//!   animating at 120Hz, GPU-upscaled, snapping to native on
//!   settle — v10's 600/720px caps were the blur Carter reported);
//! - presentation is EGL swap at display refresh (no busy spin),
//!   and the caller presents only when the visual key changed
//!   outside active animation (no identical-frame presents).
//!
//! If EGL/GLES3 initialisation or presentation fails at any point the
//! caller falls back to the v9 software path (ANativeWindow lock +
//! copy); this module never panics on GL errors, it reports `false`.
//!
//! Only system libraries are linked: libEGL.so / libGLESv3.so.

#![allow(non_camel_case_types, dead_code)]

use std::ffi::{c_char, c_int, c_uint, c_void, CString};
use std::ptr;

// ---------------------------------------------------------------- EGL
type EGLDisplay = *mut c_void;
type EGLConfig = *mut c_void;
type EGLContext = *mut c_void;
type EGLSurface = *mut c_void;
type EGLBoolean = c_uint;
type EGLint = c_int;

const EGL_DEFAULT_DISPLAY: *mut c_void = ptr::null_mut();
const EGL_NO_CONTEXT: EGLContext = ptr::null_mut();
const EGL_NO_SURFACE: EGLSurface = ptr::null_mut();
const EGL_TRUE: EGLBoolean = 1;
const EGL_RED_SIZE: EGLint = 0x3024;
const EGL_GREEN_SIZE: EGLint = 0x3023;
const EGL_BLUE_SIZE: EGLint = 0x3022;
const EGL_ALPHA_SIZE: EGLint = 0x3021;
const EGL_SURFACE_TYPE: EGLint = 0x3033;
const EGL_WINDOW_BIT: EGLint = 0x0004;
const EGL_RENDERABLE_TYPE: EGLint = 0x3040;
const EGL_OPENGL_ES3_BIT: EGLint = 0x0040;
const EGL_CONTEXT_CLIENT_VERSION: EGLint = 0x3098;
const EGL_NONE: EGLint = 0x3038;

#[link(name = "EGL")]
extern "C" {
    fn eglGetDisplay(display_id: *mut c_void) -> EGLDisplay;
    fn eglInitialize(dpy: EGLDisplay, major: *mut EGLint, minor: *mut EGLint) -> EGLBoolean;
    fn eglChooseConfig(
        dpy: EGLDisplay,
        attrib_list: *const EGLint,
        configs: *mut EGLConfig,
        config_size: EGLint,
        num_config: *mut EGLint,
    ) -> EGLBoolean;
    fn eglCreateContext(
        dpy: EGLDisplay,
        config: EGLConfig,
        share: EGLContext,
        attrib_list: *const EGLint,
    ) -> EGLContext;
    fn eglCreateWindowSurface(
        dpy: EGLDisplay,
        config: EGLConfig,
        window: *mut c_void,
        attrib_list: *const EGLint,
    ) -> EGLSurface;
    fn eglMakeCurrent(
        dpy: EGLDisplay,
        draw: EGLSurface,
        read: EGLSurface,
        ctx: EGLContext,
    ) -> EGLBoolean;
    fn eglSwapBuffers(dpy: EGLDisplay, surface: EGLSurface) -> EGLBoolean;
    fn eglSwapInterval(dpy: EGLDisplay, interval: EGLint) -> EGLBoolean;
    fn eglDestroySurface(dpy: EGLDisplay, surface: EGLSurface) -> EGLBoolean;
    fn eglDestroyContext(dpy: EGLDisplay, ctx: EGLContext) -> EGLBoolean;
    fn eglTerminate(dpy: EGLDisplay) -> EGLBoolean;
    fn eglGetError() -> EGLint;
}

// ---------------------------------------------------------------- GLES3
type GLenum = c_uint;
type GLuint = c_uint;
type GLint = c_int;
type GLsizei = c_int;
type GLfloat = f32;
type GLboolean = u8;

const GL_FALSE: GLboolean = 0;
const GL_TRUE: GLboolean = 1;
const GL_TRIANGLE_STRIP: GLenum = 0x0005;
const GL_TEXTURE_2D: GLenum = 0x0DE1;
const GL_TEXTURE0: GLenum = 0x84C0;
const GL_RGBA: GLenum = 0x1908;
const GL_RGBA8: GLenum = 0x8058;
const GL_UNSIGNED_BYTE: GLenum = 0x1401;
const GL_TEXTURE_MIN_FILTER: GLenum = 0x2801;
const GL_TEXTURE_MAG_FILTER: GLenum = 0x2800;
const GL_TEXTURE_WRAP_S: GLenum = 0x2802;
const GL_TEXTURE_WRAP_T: GLenum = 0x2803;
const GL_LINEAR: GLint = 0x2601;
const GL_CLAMP_TO_EDGE: GLint = 0x812F;
const GL_VERTEX_SHADER: GLenum = 0x8B31;
const GL_FRAGMENT_SHADER: GLenum = 0x8B30;
const GL_COMPILE_STATUS: GLenum = 0x8B81;
const GL_LINK_STATUS: GLenum = 0x8B82;
const GL_COLOR_BUFFER_BIT: GLenum = 0x4000;
const GL_BLEND: GLenum = 0x0BE2;
const GL_SRC_ALPHA: GLenum = 0x0302;
const GL_ONE_MINUS_SRC_ALPHA: GLenum = 0x0303;
const GL_ONE: GLenum = 0x0001;
const GL_UNPACK_ALIGNMENT: GLenum = 0x0CF5;

#[link(name = "GLESv3")]
extern "C" {
    fn glViewport(x: GLint, y: GLint, w: GLsizei, h: GLsizei);
    fn glClearColor(r: GLfloat, g: GLfloat, b: GLfloat, a: GLfloat);
    fn glClear(mask: GLenum);
    fn glEnable(cap: GLenum);
    fn glDisable(cap: GLenum);
    fn glBlendFunc(sfactor: GLenum, dfactor: GLenum);
    fn glGenTextures(n: GLsizei, textures: *mut GLuint);
    fn glDeleteTextures(n: GLsizei, textures: *const GLuint);
    fn glBindTexture(target: GLenum, texture: GLuint);
    fn glActiveTexture(texture: GLenum);
    fn glTexParameteri(target: GLenum, pname: GLenum, param: GLint);
    fn glTexImage2D(
        target: GLenum,
        level: GLint,
        internal: GLint,
        w: GLsizei,
        h: GLsizei,
        border: GLint,
        format: GLenum,
        ty: GLenum,
        pixels: *const c_void,
    );
    fn glTexSubImage2D(
        target: GLenum,
        level: GLint,
        x: GLint,
        y: GLint,
        w: GLsizei,
        h: GLsizei,
        format: GLenum,
        ty: GLenum,
        pixels: *const c_void,
    );
    fn glPixelStorei(pname: GLenum, param: GLint);
    fn glCreateShader(ty: GLenum) -> GLuint;
    fn glShaderSource(
        shader: GLuint,
        count: GLsizei,
        strings: *const *const c_char,
        lengths: *const GLint,
    );
    fn glCompileShader(shader: GLuint);
    fn glGetShaderiv(shader: GLuint, pname: GLenum, params: *mut GLint);
    fn glGetShaderInfoLog(
        shader: GLuint,
        max: GLsizei,
        length: *mut GLsizei,
        log: *mut c_char,
    );
    fn glCreateProgram() -> GLuint;
    fn glAttachShader(program: GLuint, shader: GLuint);
    fn glLinkProgram(program: GLuint);
    fn glGetProgramiv(program: GLuint, pname: GLenum, params: *mut GLint);
    fn glGetProgramInfoLog(
        program: GLuint,
        max: GLsizei,
        length: *mut GLsizei,
        log: *mut c_char,
    );
    fn glUseProgram(program: GLuint);
    fn glDeleteShader(shader: GLuint);
    fn glDeleteProgram(program: GLuint);
    fn glGetUniformLocation(program: GLuint, name: *const c_char) -> GLint;
    fn glUniform1i(loc: GLint, v: GLint);
    fn glUniform1f(loc: GLint, v: GLfloat);
    fn glUniform2f(loc: GLint, x: GLfloat, y: GLfloat);
    fn glUniform4f(loc: GLint, x: GLfloat, y: GLfloat, z: GLfloat, w: GLfloat);
    fn glGenVertexArrays(n: GLsizei, arrays: *mut GLuint);
    fn glBindVertexArray(array: GLuint);
    fn glDeleteVertexArrays(n: GLsizei, arrays: *const GLuint);
    fn glDrawArrays(mode: GLenum, first: GLint, count: GLsizei);
    fn glGetError() -> GLenum;
}

const VERT: &str = r#"#version 300 es
uniform vec4 u_rect;   // left, top, width, height in NDC
uniform vec4 u_uv;     // u0, v0, du, dv (v0 = canvas top row)
uniform vec4 u_dp;     // left, top, width, height in dp
out vec2 v_uv;
out vec2 v_dp;
void main() {
    vec2 p = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1));
    gl_Position = vec4(u_rect.x + p.x * u_rect.z,
                       u_rect.y - p.y * u_rect.w, 0.0, 1.0);
    v_uv = u_uv.xy + p * u_uv.zw;
    v_dp = u_dp.xy + p * u_dp.zw;
}
"#;

// Fragment modes (u_mode):
//  0 textured quad (alpha, optional unsharp mask for GPU upscale)
//  1 TabReveal old page: push displacement + blur + scale/fade,
//    discarded inside the wave disc
//  2 TabReveal new page: circular clip + rim glass edge/shine
//    (navbar strip exempt from the clip, as in the original where
//    the bar is drawn after the wave)
//  3 backdrop blur + dim (Telegram card / search veil)
//  4 accent ring (glow + line), procedural
//  5 solid colour quad
const FRAG: &str = r#"#version 300 es
precision highp float;
uniform sampler2D u_tex;
uniform int u_mode;
uniform float u_alpha;
uniform vec2 u_center;    // wave centre, dp
uniform float u_radius;   // wave disc radius, dp
uniform float u_force;    // wave force 1-t^3
uniform float u_t;        // wave progress 0..1
uniform float u_scale;    // old-page scale k / new-page scale
uniform float u_blur;     // blur radius in uv units (x)
uniform float u_dim;      // backdrop dim 0..1
uniform float u_sharpen;  // unsharp amount
uniform vec2 u_texel;     // 1/texture size
uniform vec2 u_dh;        // (360, design height dp)
uniform vec4 u_accent;    // rgb + unused
uniform vec4 u_solid;
in vec2 v_uv;
in vec2 v_dp;
out vec4 frag;

vec4 blur_sample(vec2 uv, float r) {
    // 13-tap poisson-ish disc; radius in uv-x units, aspect-corrected
    vec2 e = vec2(r, r * u_texel.y / max(u_texel.x, 1e-6));
    vec4 s = texture(u_tex, uv) * 0.20;
    s += texture(u_tex, uv + vec2( e.x, 0.0)) * 0.10;
    s += texture(u_tex, uv + vec2(-e.x, 0.0)) * 0.10;
    s += texture(u_tex, uv + vec2(0.0,  e.y)) * 0.10;
    s += texture(u_tex, uv + vec2(0.0, -e.y)) * 0.10;
    s += texture(u_tex, uv + e * 0.7071) * 0.075;
    s += texture(u_tex, uv - e * 0.7071) * 0.075;
    s += texture(u_tex, uv + vec2(e.x, -e.y) * 0.7071) * 0.075;
    s += texture(u_tex, uv + vec2(-e.x, e.y) * 0.7071) * 0.075;
    s += texture(u_tex, uv + e * 0.35) * 0.05;
    s += texture(u_tex, uv - e * 0.35) * 0.05;
    return s;
}

void main() {
    if (u_mode == 5) {
        frag = vec4(u_solid.rgb, u_solid.a * u_alpha);
        return;
    }
    if (u_mode == 4) {
        float d = length(v_dp - u_center);
        float glow = (1.0 - smoothstep(0.0, 16.0, abs(d - u_radius))) * (55.0 / 255.0);
        float line = (1.0 - smoothstep(0.4, 1.6, abs(d - u_radius))) * (200.0 / 255.0);
        float a = max(glow, line) * (1.0 - u_t) * u_alpha;
        frag = vec4(u_accent.rgb, a);
        return;
    }
    if (u_mode == 1) {
        // old page: discard inside disc (navbar strip exempt is not
        // needed here; the new page + bar cover it)
        float dist = length(v_dp - u_center);
        if (dist < u_radius) discard;
        // source dp: undo old-page scale about the pivot
        vec2 src = u_center + (v_dp - u_center) / max(u_scale, 0.01);
        // push: sample pulled toward centre ahead of the wavefront,
        // amount 48*force*exp(-0.9*x), x=(dist-r)/40 (original)
        float x = (dist - u_radius) / 40.0;
        if (x > -1.0 && x < 5.0 && dist > 1.0) {
            float push = 48.0 * u_force * exp(-0.9 * max(x, 0.0));
            src -= (v_dp - u_center) / dist * push;
        }
        vec2 uv = src / u_dh;
        if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) discard;
        vec4 c = u_blur > 0.0001 ? blur_sample(uv, u_blur) : texture(u_tex, uv);
        frag = vec4(c.rgb, u_alpha);
        return;
    }
    if (u_mode == 2) {
        float dist = length(v_dp - u_center);
        bool nav_strip = v_dp.y > u_dh.y - 92.0;
        if (dist > u_radius && !nav_strip) discard;
        // new page scaled about pivot: source dp undo (navbar strip
        // unscaled, as in the original where the bar draws after)
        vec2 src = nav_strip ? v_dp
                             : u_center + (v_dp - u_center) / max(u_scale, 0.01);
        vec2 uv = src / u_dh;
        // rim glass edge: within 34dp of the disc edge, pull the
        // sample toward the centre + white shine (original RIM)
        float e = clamp(u_radius - dist, 0.0, 34.0);
        float k = 1.0 - e / 34.0;
        float shine = 0.0;
        if (k > 0.0 && dist > 1.0 && !nav_strip) {
            float pull = 26.0 * u_force * k * k;
            src -= (v_dp - u_center) / dist * pull;
            uv = src / u_dh;
            shine = 0.22 * k * k * k;
        }
        vec4 c = texture(u_tex, clamp(uv, 0.0, 1.0));
        frag = vec4(min(c.rgb + shine, 1.0), u_alpha);
        return;
    }
    if (u_mode == 3) {
        vec4 c = blur_sample(v_uv, u_blur);
        frag = vec4(c.rgb * (1.0 - u_dim), u_alpha);
        return;
    }
    // mode 0
    vec4 c = texture(u_tex, v_uv);
    if (u_sharpen > 0.001) {
        vec3 blur = texture(u_tex, v_uv + vec2(u_texel.x, 0.0)).rgb
                  + texture(u_tex, v_uv - vec2(u_texel.x, 0.0)).rgb
                  + texture(u_tex, v_uv + vec2(0.0, u_texel.y)).rgb
                  + texture(u_tex, v_uv - vec2(0.0, u_texel.y)).rgb;
        c.rgb = clamp(c.rgb + (c.rgb - blur * 0.25) * u_sharpen, 0.0, 1.0);
    }
    frag = vec4(c.rgb, c.a * u_alpha);
}
"#;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TexSlot {
    Main = 0,
    Old = 1,
    Overlay = 2,
    Card = 3,
}

struct Tex {
    id: GLuint,
    w: usize,
    h: usize,
}

pub struct Gpu {
    display: EGLDisplay,
    config: EGLConfig,
    context: EGLContext,
    surface: EGLSurface,
    window: *mut c_void,
    pub win_w: usize,
    pub win_h: usize,
    program: GLuint,
    vao: GLuint,
    tex: [Option<Tex>; 4],
    loc: [GLint; 16],
    loc_accent: GLint,
    loc_solid: GLint,
}

const LOC_NAMES: [&str; 16] = [
    "u_rect", "u_uv", "u_dp", "u_tex", "u_mode", "u_alpha", "u_center",
    "u_radius", "u_force", "u_t", "u_scale", "u_blur", "u_dim",
    "u_sharpen", "u_texel", "u_dh",
];

fn compile_shader(ty: GLenum, src: &str) -> Option<GLuint> {
    unsafe {
        let sh = glCreateShader(ty);
        if sh == 0 {
            return None;
        }
        let csrc = CString::new(src).ok()?;
        let ptrs = [csrc.as_ptr()];
        glShaderSource(sh, 1, ptrs.as_ptr(), ptr::null());
        glCompileShader(sh);
        let mut ok: GLint = 0;
        glGetShaderiv(sh, GL_COMPILE_STATUS, &mut ok);
        if ok != GL_TRUE as GLint {
            let mut log = [0 as c_char; 1024];
            let mut len: GLsizei = 0;
            glGetShaderInfoLog(sh, 1024, &mut len, log.as_mut_ptr());
            let msg = String::from_utf8_lossy(
                &log[..len.max(0) as usize]
                    .iter()
                    .map(|c| *c as u8)
                    .collect::<Vec<_>>(),
            )
            .into_owned();
            eprintln!("zed-rust gpu: shader compile failed: {msg}");
            glDeleteShader(sh);
            return None;
        }
        Some(sh)
    }
}

impl Gpu {
    /// Create EGL display/context/surface on `window`
    /// (ANativeWindow*). Returns None on any failure; caller falls
    /// back to the software path.
    pub fn new(window: *mut c_void, win_w: usize, win_h: usize) -> Option<Gpu> {
        unsafe {
            let display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
            if display.is_null() {
                eprintln!("zed-rust gpu: eglGetDisplay failed");
                return None;
            }
            let (mut major, mut minor): (EGLint, EGLint) = (0, 0);
            if eglInitialize(display, &mut major, &mut minor) != EGL_TRUE {
                eprintln!("zed-rust gpu: eglInitialize failed {:#x}", eglGetError());
                return None;
            }
            let cfg_attribs: [EGLint; 13] = [
                EGL_RED_SIZE, 8,
                EGL_GREEN_SIZE, 8,
                EGL_BLUE_SIZE, 8,
                EGL_ALPHA_SIZE, 8,
                EGL_SURFACE_TYPE, EGL_WINDOW_BIT,
                EGL_RENDERABLE_TYPE, EGL_OPENGL_ES3_BIT,
                EGL_NONE,
            ];
            let mut config: EGLConfig = ptr::null_mut();
            let mut num: EGLint = 0;
            if eglChooseConfig(display, cfg_attribs.as_ptr(), &mut config, 1, &mut num)
                != EGL_TRUE
                || num < 1
                || config.is_null()
            {
                eprintln!("zed-rust gpu: eglChooseConfig failed {:#x}", eglGetError());
                eglTerminate(display);
                return None;
            }
            let ctx_attribs: [EGLint; 3] = [EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE];
            let context = eglCreateContext(
                display,
                config,
                EGL_NO_CONTEXT,
                ctx_attribs.as_ptr(),
            );
            if context.is_null() {
                eprintln!("zed-rust gpu: eglCreateContext failed {:#x}", eglGetError());
                eglTerminate(display);
                return None;
            }
            // No size attributes: the EGL surface is the window's
            // own size (never a fixed render size), and the
            // viewport in begin_frame matches it, so a native-width
            // scene texture maps 1:1 onto device pixels.
            let surface = eglCreateWindowSurface(display, config, window, ptr::null());
            if surface.is_null() {
                eprintln!("zed-rust gpu: eglCreateWindowSurface failed {:#x}", eglGetError());
                eglDestroyContext(display, context);
                eglTerminate(display);
                return None;
            }
            if eglMakeCurrent(display, surface, surface, context) != EGL_TRUE {
                eprintln!("zed-rust gpu: eglMakeCurrent failed {:#x}", eglGetError());
                eglDestroySurface(display, surface);
                eglDestroyContext(display, context);
                eglTerminate(display);
                return None;
            }
            eglSwapInterval(display, 1);

            let vs = compile_shader(GL_VERTEX_SHADER, VERT)?;
            let fs = compile_shader(GL_FRAGMENT_SHADER, FRAG)?;
            let program = glCreateProgram();
            glAttachShader(program, vs);
            glAttachShader(program, fs);
            glLinkProgram(program);
            glDeleteShader(vs);
            glDeleteShader(fs);
            let mut ok: GLint = 0;
            glGetProgramiv(program, GL_LINK_STATUS, &mut ok);
            if ok != GL_TRUE as GLint {
                let mut log = [0 as c_char; 1024];
                let mut len: GLsizei = 0;
                glGetProgramInfoLog(program, 1024, &mut len, log.as_mut_ptr());
                let msg = String::from_utf8_lossy(
                    &log[..len.max(0) as usize]
                        .iter()
                        .map(|c| *c as u8)
                        .collect::<Vec<_>>(),
                )
                .into_owned();
                eprintln!("zed-rust gpu: program link failed: {msg}");
                glDeleteProgram(program);
                eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
                eglDestroySurface(display, surface);
                eglDestroyContext(display, context);
                eglTerminate(display);
                return None;
            }
            let mut vao: GLuint = 0;
            glGenVertexArrays(1, &mut vao);
            glBindVertexArray(vao);
            glUseProgram(program);
            glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
            glDisable(GL_BLEND);
            let mut loc = [-1 as GLint; 16];
            for (i, name) in LOC_NAMES.iter().enumerate() {
                if let Ok(cname) = CString::new(*name) {
                    loc[i] = glGetUniformLocation(program, cname.as_ptr());
                }
            }
            let loc_accent = CString::new("u_accent")
                .map(|n| glGetUniformLocation(program, n.as_ptr()))
                .unwrap_or(-1);
            let loc_solid = CString::new("u_solid")
                .map(|n| glGetUniformLocation(program, n.as_ptr()))
                .unwrap_or(-1);
            let _ = glGetError();
            eprintln!("zed-rust gpu: EGL {major}.{minor} GLES3 ready {win_w}x{win_h}");
            Some(Gpu {
                display,
                config,
                context,
                surface,
                window,
                win_w,
                win_h,
                program,
                vao,
                tex: [None, None, None, None],
                loc,
                loc_accent,
                loc_solid,
            })
        }
    }

    /// Window changed (resize / background-foreground): recreate the
    /// EGL surface, keep context + textures. False = GPU unusable.
    pub fn set_window(&mut self, window: *mut c_void, win_w: usize, win_h: usize) -> bool {
        if window == self.window && win_w == self.win_w && win_h == self.win_h {
            return true;
        }
        unsafe {
            eglMakeCurrent(self.display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
            if !self.surface.is_null() {
                eglDestroySurface(self.display, self.surface);
                self.surface = EGL_NO_SURFACE;
            }
            let surface =
                eglCreateWindowSurface(self.display, self.config, window, ptr::null());
            if surface.is_null() {
                eprintln!("zed-rust gpu: surface recreate failed {:#x}", eglGetError());
                return false;
            }
            self.surface = surface;
            self.window = window;
            self.win_w = win_w;
            self.win_h = win_h;
            if eglMakeCurrent(self.display, surface, surface, self.context) != EGL_TRUE {
                eprintln!("zed-rust gpu: makeCurrent after resize failed {:#x}", eglGetError());
                return false;
            }
            eglSwapInterval(self.display, 1);
            glUseProgram(self.program);
            glBindVertexArray(self.vao);
            true
        }
    }

    /// Upload a full canvas (packed RGBA u32, row 0 = top) into a
    /// slot. Same-size uploads reuse the texture via
    /// glTexSubImage2D (no realloc); a size change (active <->
    /// settled width, resize) reallocates that slot once. No PBO:
    /// without a device to validate against, the synchronous
    /// sub-image upload is the predictable path, and partial/dirty
    /// uploads would not help scroll/wave, which dirty every pixel.
    pub fn upload(&mut self, slot: TexSlot, px: &[u32], w: usize, h: usize) {
        if w == 0 || h == 0 || px.len() < w * h {
            return;
        }
        unsafe {
            glActiveTexture(GL_TEXTURE0);
            let entry = &mut self.tex[slot as usize];
            let need_new = match entry {
                Some(t) => t.w != w || t.h != h,
                None => true,
            };
            if need_new {
                if let Some(old) = entry.take() {
                    glDeleteTextures(1, &old.id);
                }
                let mut id: GLuint = 0;
                glGenTextures(1, &mut id);
                glBindTexture(GL_TEXTURE_2D, id);
                // LINEAR both ways, deliberately no mipmaps:
                // generating them per upload would cost more than
                // the raster it saves, and at the settled 1:1
                // mapping LINEAR samples texel centres exactly.
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
                glTexImage2D(
                    GL_TEXTURE_2D, 0, GL_RGBA8 as GLint, w as GLsizei, h as GLsizei,
                    0, GL_RGBA, GL_UNSIGNED_BYTE, px.as_ptr() as *const c_void,
                );
                *entry = Some(Tex { id, w, h });
            } else if let Some(t) = entry {
                glBindTexture(GL_TEXTURE_2D, t.id);
                glTexSubImage2D(
                    GL_TEXTURE_2D, 0, 0, 0, w as GLsizei, h as GLsizei,
                    GL_RGBA, GL_UNSIGNED_BYTE, px.as_ptr() as *const c_void,
                );
            }
        }
    }

    pub fn has_tex(&self, slot: TexSlot) -> bool {
        self.tex[slot as usize].is_some()
    }

    pub fn begin_frame(&mut self, clear_rgb: (f32, f32, f32)) {
        unsafe {
            glViewport(0, 0, self.win_w as GLsizei, self.win_h as GLsizei);
            glClearColor(clear_rgb.0, clear_rgb.1, clear_rgb.2, 1.0);
            glClear(GL_COLOR_BUFFER_BIT);
            glDisable(GL_BLEND);
            glUseProgram(self.program);
            glBindVertexArray(self.vao);
            glUniform1i(self.loc[3], 0);
        }
    }

    /// Draw one quad. `rect_dp` = (x, y, w, h) in dp (360-wide design
    /// space, dh = design height); `uv` = (u0, v0, du, dv).
    #[allow(clippy::too_many_arguments)]
    pub fn quad(
        &mut self,
        slot: Option<TexSlot>,
        mode: i32,
        rect_dp: (f32, f32, f32, f32),
        uv: (f32, f32, f32, f32),
        dh: f32,
        alpha: f32,
        blend: bool,
    ) {
        unsafe {
            if blend {
                glEnable(GL_BLEND);
                glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);
            } else {
                glDisable(GL_BLEND);
            }
            if let Some(s) = slot {
                if let Some(t) = &self.tex[s as usize] {
                    glActiveTexture(GL_TEXTURE0);
                    glBindTexture(GL_TEXTURE_2D, t.id);
                    glUniform2f(self.loc[14], 1.0 / t.w as f32, 1.0 / t.h as f32);
                }
            }
            let (x, y, w, h) = rect_dp;
            glUniform4f(
                self.loc[0],
                x / 360.0 * 2.0 - 1.0,
                1.0 - y / dh * 2.0,
                w / 360.0 * 2.0,
                h / dh * 2.0,
            );
            glUniform4f(self.loc[1], uv.0, uv.1, uv.2, uv.3);
            glUniform4f(self.loc[2], x, y, w, h);
            glUniform1i(self.loc[4], mode);
            glUniform1f(self.loc[5], alpha);
            glUniform2f(self.loc[15], 360.0, dh);
            glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
        }
    }

    pub fn set_wave(&mut self, cx: f32, cy: f32, r: f32, force: f32, t: f32, scale: f32, blur_uv: f32) {
        unsafe {
            glUniform2f(self.loc[6], cx, cy);
            glUniform1f(self.loc[7], r);
            glUniform1f(self.loc[8], force);
            glUniform1f(self.loc[9], t);
            glUniform1f(self.loc[10], scale);
            glUniform1f(self.loc[11], blur_uv);
        }
    }

    pub fn set_dim_blur(&mut self, dim: f32, blur_uv: f32) {
        unsafe {
            glUniform1f(self.loc[12], dim);
            glUniform1f(self.loc[11], blur_uv);
        }
    }

    pub fn set_sharpen(&mut self, amount: f32) {
        unsafe {
            glUniform1f(self.loc[13], amount);
        }
    }

    pub fn set_accent(&mut self, rgb: (f32, f32, f32)) {
        unsafe {
            glUniform4f(self.loc_accent, rgb.0, rgb.1, rgb.2, 1.0);
        }
    }

    pub fn set_solid(&mut self, rgba: (f32, f32, f32, f32)) {
        unsafe {
            glUniform4f(self.loc_solid, rgba.0, rgba.1, rgba.2, rgba.3);
        }
    }

    /// Swap buffers (vsync-paced). False = surface/context lost;
    /// caller drops GPU and falls back / re-inits.
    pub fn present(&mut self) -> bool {
        unsafe {
            if eglSwapBuffers(self.display, self.surface) != EGL_TRUE {
                eprintln!("zed-rust gpu: eglSwapBuffers failed {:#x}", eglGetError());
                return false;
            }
            true
        }
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe {
            // Delete GL objects while the context is still current.
            if !self.surface.is_null() && !self.context.is_null() {
                eglMakeCurrent(self.display, self.surface, self.surface, self.context);
            }
            for t in self.tex.iter_mut() {
                if let Some(t) = t.take() {
                    glDeleteTextures(1, &t.id);
                }
            }
            if self.vao != 0 {
                glDeleteVertexArrays(1, &self.vao);
            }
            if self.program != 0 {
                glDeleteProgram(self.program);
            }
            eglMakeCurrent(self.display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
            if !self.surface.is_null() {
                eglDestroySurface(self.display, self.surface);
            }
            if !self.context.is_null() {
                eglDestroyContext(self.display, self.context);
            }
            eglTerminate(self.display);
        }
    }
}
