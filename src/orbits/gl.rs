//! Orbits on the GPU, at the view's full resolution, in Slint's OpenGL context: OpenGL ES 3
//! (Linux, through EGL), OpenGL 3.2 and later, or the OpenGL 2.1 that macOS gives Slint.
//!
//! The same picture as the CPU's `Scene::draw`, pass for pass, from the same `Layer`s:
//! 1. every point as a sprite, added (blend ONE, ONE) into a half-float target: a small dot
//!    as a bilinear splat over the pixels it falls between, a large one as a soft round dot;
//! 2. the glow: that light summed into cells of `glow_cell` pixels, blurred across and down
//!    twice with three taps (nothing past the edges, as on the CPU);
//! 3. the backdrop's gradient, plus the light and the glow through the soft clip, dithered
//!    into an 8-bit texture that Slint draws as the view's image. No sRGB conversion: the
//!    light adds up in the same values the CPU's does.
//! It draws in Slint's context just before Slint draws the window (the rendering notifier),
//! and puts back the state it touches.

use super::scene::{glow_cell, Layer, Scene, BLOOM, ONE, SOFT_CLIP};
use glow::HasContext;

/// Which shading language the context takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Flavour {
    /// OpenGL ES 3.0 and later: GLSL ES 3.00.
    Es3,
    /// OpenGL 3.2 and later: GLSL 1.50.
    Gl32,
    /// OpenGL 2.1 (macOS's legacy context) to 3.1: GLSL 1.20, point sprites switched on.
    Gl21,
}

impl Flavour {
    pub fn of(v: &glow::Version) -> Option<Flavour> {
        match (v.is_embedded, v.major, v.minor) {
            (true, 3.., _) => Some(Flavour::Es3),
            (true, ..) => None,
            (false, 4.., _) | (false, 3, 2..) => Some(Flavour::Gl32),
            (false, 2, 1..) | (false, 3, _) => Some(Flavour::Gl21),
            _ => None,
        }
    }

    fn head(self, fragment: bool) -> String {
        let (version, io) = match self {
            Flavour::Es3 => ("#version 300 es\nprecision highp float;\nprecision highp int;\n", true),
            Flavour::Gl32 => ("#version 150\n", true),
            Flavour::Gl21 => ("#version 120\n", false),
        };
        let mut h = version.to_string();
        if io {
            h += "#define IN in\n#define TEX texture\n";
            if fragment {
                h += "out vec4 frag_out;\n#define FRAG frag_out\n";
            }
        } else {
            h += "#define IN attribute\n#define TEX texture2D\n#define FRAG gl_FragColor\n";
        }
        h
    }
}

/// A texture with a framebuffer drawing into it.
struct Target {
    tex: glow::Texture,
    fbo: glow::Framebuffer,
    w: i32,
    h: i32,
}

pub struct Renderer {
    gl: glow::Context,
    flavour: Flavour,
    points: Program,
    down: Program,
    blur: Program,
    compose: Program,
    /// Its own vertex array where the context has them (not in macOS's 2.1).
    vao: Option<glow::VertexArray>,
    /// The points (each subset's in turn), and one triangle over the whole view.
    vbo: glow::Buffer,
    quad: glow::Buffer,
    /// Which scene, and which version of each subset's points, `vbo` holds.
    uploaded: Option<(u64, usize, usize)>,
    gens: Vec<u64>,
    max_sprite: f32,
    acc: Option<Target>,
    glow_a: Option<Target>,
    glow_b: Option<Target>,
    out: Option<Target>,
    layers: Vec<Layer>,
}

struct Program {
    id: glow::Program,
    loc: std::collections::HashMap<&'static str, glow::UniformLocation>,
}

impl Program {
    fn at(&self, name: &str) -> Option<&glow::UniformLocation> {
        self.loc.get(name)
    }
}

const POINTS_VS: &str = r#"
IN vec2 a_pos;
uniform vec2 u_k;
uniform vec2 u_size;
uniform float u_sprite;
void main() {
    float sx = u_size.x * 0.5 + a_pos.x * u_k.x - a_pos.y * u_k.y;
    float sy = u_size.y * 0.5 - (a_pos.x * u_k.y + a_pos.y * u_k.x);
    // The CPU's pixel i sits at i, GL's pixel centre at i + 0.5; the top is at +1.
    gl_Position = vec4((sx + 0.5) / u_size.x * 2.0 - 1.0, 1.0 - (sy + 0.5) / u_size.y * 2.0, 0.0, 1.0);
    gl_PointSize = u_sprite;
}
"#;

const POINTS_FS: &str = r#"
uniform float u_sprite;
uniform float u_radius;
uniform float u_small;
uniform vec3 u_col;
void main() {
    vec2 d = (gl_PointCoord - 0.5) * u_sprite;
    float w;
    if (u_small > 0.5) {
        // Bilinear: the light shared between the pixels the point falls between.
        w = max(0.0, 1.0 - abs(d.x)) * max(0.0, 1.0 - abs(d.y));
    } else {
        float q = dot(d, d) / (u_radius * u_radius);
        if (q >= 1.0) discard;
        w = (1.0 - q) * (1.0 - q);
    }
    FRAG = vec4(u_col * w, 0.0);
}
"#;

const QUAD_VS: &str = r#"
IN vec2 a_pos;
void main() {
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const DOWN_FS: &str = r#"
uniform sampler2D u_src;
uniform float u_cell;
uniform vec2 u_src_size;
void main() {
    vec2 g = floor(gl_FragCoord.xy) * u_cell;
    vec3 sum = vec3(0.0);
    for (int y = 0; y < 64; y++) {
        if (float(y) >= u_cell) break;
        for (int x = 0; x < 64; x++) {
            if (float(x) >= u_cell) break;
            vec2 p = g + vec2(float(x), float(y));
            if (p.x < u_src_size.x && p.y < u_src_size.y) sum += TEX(u_src, (p + 0.5) / u_src_size).rgb;
        }
    }
    FRAG = vec4(sum, 0.0);
}
"#;

const BLUR_FS: &str = r#"
uniform sampler2D u_src;
uniform vec2 u_dir;
uniform vec2 u_size;
vec3 at(vec2 p) {
    if (p.x < 0.0 || p.y < 0.0 || p.x >= u_size.x || p.y >= u_size.y) return vec3(0.0);
    return TEX(u_src, (p + 0.5) / u_size).rgb;
}
void main() {
    vec2 p = floor(gl_FragCoord.xy);
    FRAG = vec4(at(p - u_dir) + at(p) + at(p + u_dir), 0.0);
}
"#;

const COMPOSE_FS: &str = r#"
uniform sampler2D u_acc;
uniform sampler2D u_glow;
uniform vec2 u_glow_size;
uniform float u_cell;
uniform float u_glow_k;
uniform vec2 u_size;
uniform vec3 u_top;
uniform vec3 u_bottom;
uniform float u_clip;
vec3 glow_at(vec2 p) {
    return TEX(u_glow, (clamp(p, vec2(0.0), u_glow_size - 1.0) + 0.5) / u_glow_size).rgb;
}
void main() {
    vec3 light = TEX(u_acc, gl_FragCoord.xy / u_size).rgb;
    // The glow between its cells' middles.
    vec2 g = max(gl_FragCoord.xy / u_cell - 0.5, vec2(0.0));
    vec2 g0 = floor(g);
    vec2 f = g - g0;
    vec3 glow = mix(mix(glow_at(g0), glow_at(g0 + vec2(1.0, 0.0)), f.x),
                    mix(glow_at(g0 + vec2(0.0, 1.0)), glow_at(g0 + vec2(1.0, 1.0)), f.x), f.y);
    light += glow * u_glow_k;
    float t = clamp((u_size.y - gl_FragCoord.y - 0.5) / max(u_size.y - 1.0, 1.0), 0.0, 1.0);
    vec3 c = mix(u_top, u_bottom, t) + (1.0 - exp(-u_clip * light));
    // Dithered under an 8-bit step, so the glow's long soft edges don't band.
    float n = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715))));
    FRAG = vec4(clamp(c + (n - 0.5) / 255.0, 0.0, 1.0), 1.0);
}
"#;

unsafe fn program(gl: &glow::Context, flavour: Flavour, vs: &str, fs: &str, uniforms: &[&'static str]) -> Result<Program, String> {
    let id = gl.create_program()?;
    let mut shaders = Vec::new();
    for (kind, src, fragment) in [(glow::VERTEX_SHADER, vs, false), (glow::FRAGMENT_SHADER, fs, true)] {
        let sh = gl.create_shader(kind)?;
        gl.shader_source(sh, &format!("{}{src}", flavour.head(fragment)));
        gl.compile_shader(sh);
        if !gl.get_shader_compile_status(sh) {
            let log = gl.get_shader_info_log(sh);
            gl.delete_shader(sh);
            for s in shaders {
                gl.delete_shader(s);
            }
            gl.delete_program(id);
            return Err(format!("shader: {}", log.trim()));
        }
        gl.attach_shader(id, sh);
        shaders.push(sh);
    }
    gl.bind_attrib_location(id, 0, "a_pos");
    if flavour == Flavour::Gl32 {
        gl.bind_frag_data_location(id, 0, "frag_out");
    }
    gl.link_program(id);
    for sh in shaders {
        gl.detach_shader(id, sh);
        gl.delete_shader(sh);
    }
    if !gl.get_program_link_status(id) {
        let log = gl.get_program_info_log(id);
        gl.delete_program(id);
        return Err(format!("link: {}", log.trim()));
    }
    let loc = uniforms.iter().filter_map(|&u| gl.get_uniform_location(id, u).map(|l| (u, l))).collect();
    Ok(Program { id, loc })
}

const POINT_SPRITE: u32 = 0x8861;

/// The GL state this touches, to put back for Slint.
struct Saved {
    fbo: Option<glow::Framebuffer>,
    viewport: [i32; 4],
    program: Option<glow::Program>,
    vao: Option<glow::VertexArray>,
    array_buffer: Option<glow::Buffer>,
    active_texture: i32,
    tex0: Option<glow::Texture>,
    tex1: Option<glow::Texture>,
    blend: bool,
    blend_func: [i32; 4],
    blend_eq: [i32; 2],
    scissor: bool,
    depth: bool,
    stencil: bool,
    cull: bool,
    point_size: bool,
    point_sprite: bool,
    color_mask: [bool; 4],
}

impl Saved {
    unsafe fn take(gl: &glow::Context, flavour: Flavour, vao: bool) -> Saved {
        let mut viewport = [0; 4];
        gl.get_parameter_i32_slice(glow::VIEWPORT, &mut viewport);
        let active_texture = gl.get_parameter_i32(glow::ACTIVE_TEXTURE);
        gl.active_texture(glow::TEXTURE0);
        let tex0 = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
        gl.active_texture(glow::TEXTURE1);
        let tex1 = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
        Saved {
            fbo: gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING),
            viewport,
            program: gl.get_parameter_program(glow::CURRENT_PROGRAM),
            vao: if vao { gl.get_parameter_vertex_array(glow::VERTEX_ARRAY_BINDING) } else { None },
            array_buffer: gl.get_parameter_buffer(glow::ARRAY_BUFFER_BINDING),
            active_texture,
            tex0,
            tex1,
            blend: gl.is_enabled(glow::BLEND),
            blend_func: [
                gl.get_parameter_i32(glow::BLEND_SRC_RGB),
                gl.get_parameter_i32(glow::BLEND_DST_RGB),
                gl.get_parameter_i32(glow::BLEND_SRC_ALPHA),
                gl.get_parameter_i32(glow::BLEND_DST_ALPHA),
            ],
            blend_eq: [gl.get_parameter_i32(glow::BLEND_EQUATION_RGB), gl.get_parameter_i32(glow::BLEND_EQUATION_ALPHA)],
            scissor: gl.is_enabled(glow::SCISSOR_TEST),
            depth: gl.is_enabled(glow::DEPTH_TEST),
            stencil: gl.is_enabled(glow::STENCIL_TEST),
            cull: gl.is_enabled(glow::CULL_FACE),
            point_size: flavour != Flavour::Es3 && gl.is_enabled(glow::PROGRAM_POINT_SIZE),
            point_sprite: flavour == Flavour::Gl21 && gl.is_enabled(POINT_SPRITE),
            color_mask: gl.get_parameter_bool_array::<4>(glow::COLOR_WRITEMASK),
        }
    }

    unsafe fn put_back(&self, gl: &glow::Context, flavour: Flavour, vao: bool) {
        let set = |cap, on: bool| if on { gl.enable(cap) } else { gl.disable(cap) };
        gl.bind_framebuffer(glow::FRAMEBUFFER, self.fbo);
        gl.viewport(self.viewport[0], self.viewport[1], self.viewport[2], self.viewport[3]);
        gl.use_program(self.program);
        if vao {
            gl.bind_vertex_array(self.vao);
        }
        gl.bind_buffer(glow::ARRAY_BUFFER, self.array_buffer);
        gl.active_texture(glow::TEXTURE1);
        gl.bind_texture(glow::TEXTURE_2D, self.tex1);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, self.tex0);
        gl.active_texture(self.active_texture as u32);
        set(glow::BLEND, self.blend);
        gl.blend_func_separate(self.blend_func[0] as u32, self.blend_func[1] as u32, self.blend_func[2] as u32, self.blend_func[3] as u32);
        gl.blend_equation_separate(self.blend_eq[0] as u32, self.blend_eq[1] as u32);
        set(glow::SCISSOR_TEST, self.scissor);
        set(glow::DEPTH_TEST, self.depth);
        set(glow::STENCIL_TEST, self.stencil);
        set(glow::CULL_FACE, self.cull);
        if flavour != Flavour::Es3 {
            set(glow::PROGRAM_POINT_SIZE, self.point_size);
        }
        if flavour == Flavour::Gl21 {
            set(POINT_SPRITE, self.point_sprite);
        }
        let m = self.color_mask;
        gl.color_mask(m[0], m[1], m[2], m[3]);
    }
}

impl Renderer {
    /// Set up in the current context. Any failure (too old a context, no half-float targets,
    /// a shader that doesn't compile) is an error, and the CPU draws instead.
    pub unsafe fn new(gl: glow::Context) -> Result<Renderer, String> {
        let v = gl.version();
        let flavour = Flavour::of(v).ok_or_else(|| format!("OpenGL{} {}.{} is too old", if v.is_embedded { " ES" } else { "" }, v.major, v.minor))?;
        Self::with(gl, flavour)
    }

    pub unsafe fn with(gl: glow::Context, flavour: Flavour) -> Result<Renderer, String> {
        // Errors left from before aren't ours.
        while gl.get_error() != glow::NO_ERROR {}
        // macOS's 2.1 context has no vertex arrays (one fails, or makes an error).
        let vao = if flavour == Flavour::Gl21 { None } else { Some(gl.create_vertex_array()?) };
        let saved = Saved::take(&gl, flavour, vao.is_some());
        let made = (|| -> Result<_, String> {
            let points = program(&gl, flavour, POINTS_VS, POINTS_FS, &["u_k", "u_size", "u_sprite", "u_radius", "u_small", "u_col"])?;
            let down = program(&gl, flavour, QUAD_VS, DOWN_FS, &["u_src", "u_cell", "u_src_size"])?;
            let blur = program(&gl, flavour, QUAD_VS, BLUR_FS, &["u_src", "u_dir", "u_size"])?;
            let compose = program(&gl, flavour, QUAD_VS, COMPOSE_FS, &["u_acc", "u_glow", "u_glow_size", "u_cell", "u_glow_k", "u_size", "u_top", "u_bottom", "u_clip"])?;
            let vbo = gl.create_buffer()?;
            let quad = gl.create_buffer()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(quad));
            let tri: [f32; 6] = [-1.0, -1.0, 3.0, -1.0, -1.0, 3.0];
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, std::slice::from_raw_parts(tri.as_ptr() as *const u8, 24), glow::STATIC_DRAW);
            let mut range = [1.0f32, 64.0];
            gl.get_parameter_f32_slice(if flavour == Flavour::Es3 { glow::ALIASED_POINT_SIZE_RANGE } else { glow::POINT_SIZE_RANGE }, &mut range);
            let err = gl.get_error();
            if err != glow::NO_ERROR {
                return Err(format!("GL error {err:#x} setting up"));
            }
            Ok(([points, down, blur, compose], vbo, quad, range[1].max(4.0)))
        })();
        saved.put_back(&gl, flavour, vao.is_some());
        let ([points, down, blur, compose], vbo, quad, max_sprite) = match made {
            Ok(m) => m,
            Err(e) => {
                if let Some(vao) = vao {
                    gl.delete_vertex_array(vao);
                }
                return Err(e);
            }
        };
        Ok(Renderer {
            gl,
            flavour,
            points,
            down,
            blur,
            compose,
            vao,
            vbo,
            quad,
            uploaded: None,
            gens: Vec::new(),
            max_sprite,
            acc: None,
            glow_a: None,
            glow_b: None,
            out: None,
            layers: Vec::new(),
        })
    }

    pub fn flavour(&self) -> Flavour {
        self.flavour
    }

    unsafe fn target(&self, w: i32, h: i32, float: bool) -> Result<Target, String> {
        let gl = &self.gl;
        let tex = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        let filter = if float { glow::NEAREST } else { glow::LINEAR } as i32;
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, filter);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, filter);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
        if float {
            let ty = if self.flavour == Flavour::Es3 { glow::HALF_FLOAT } else { glow::FLOAT };
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA16F as i32, w, h, 0, glow::RGBA, ty, glow::PixelUnpackData::Slice(None));
        } else {
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
        }
        let fbo = gl.create_framebuffer()?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
        let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
        if status != glow::FRAMEBUFFER_COMPLETE {
            gl.delete_framebuffer(fbo);
            gl.delete_texture(tex);
            return Err(format!("can't draw into a {} texture ({status:#x})", if float { "half-float" } else { "RGBA8" }));
        }
        Ok(Target { tex, fbo, w, h })
    }

    unsafe fn drop_target(&self, t: Option<Target>) {
        if let Some(t) = t {
            self.gl.delete_framebuffer(t.fbo);
            self.gl.delete_texture(t.tex);
        }
    }

    unsafe fn sized(&mut self, w: i32, h: i32) -> Result<(), String> {
        if self.out.as_ref().is_some_and(|t| t.w == w && t.h == h) {
            return Ok(());
        }
        for t in [self.acc.take(), self.glow_a.take(), self.glow_b.take(), self.out.take()] {
            self.drop_target(t);
        }
        let cell = glow_cell(h as usize) as i32;
        let (gw, gh) = ((w + cell - 1) / cell, (h + cell - 1) / cell);
        self.acc = Some(self.target(w, h, true)?);
        self.glow_a = Some(self.target(gw, gh, true)?);
        self.glow_b = Some(self.target(gw, gh, true)?);
        self.out = Some(self.target(w, h, false)?);
        Ok(())
    }

    /// Bring the GPU's copy of the points up to date.
    unsafe fn upload(&mut self, scene: &Scene) {
        let gl = &self.gl;
        let (n, per) = scene.shape();
        let stride = (per * 8) as i32;
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
        if self.uploaded != Some((scene.epoch(), n, per)) {
            gl.buffer_data_size(glow::ARRAY_BUFFER, stride * n as i32, glow::DYNAMIC_DRAW);
            self.gens = vec![u64::MAX; n];
            self.uploaded = Some((scene.epoch(), n, per));
        }
        for i in 0..n {
            let (pts, gen) = scene.points(i);
            if self.gens[i] != gen {
                let bytes = std::slice::from_raw_parts(pts.as_ptr() as *const u8, pts.len() * 8);
                gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, stride * i as i32, bytes);
                self.gens[i] = gen;
            }
        }
    }

    /// Point attribute 0 at `buffer`'s pairs of floats, and nothing else.
    unsafe fn attribute(&self, buffer: glow::Buffer) {
        let gl = &self.gl;
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 8, 0);
    }

    /// Draw `scene` at `w` × `h` into the output texture, which is returned (bottom row first).
    pub unsafe fn render(&mut self, scene: &Scene, w: u32, h: u32) -> Result<(glow::Texture, u32, u32), String> {
        let (w, h) = (w.max(2) as i32, h.max(2) as i32);
        let saved = Saved::take(&self.gl, self.flavour, self.vao.is_some());
        while self.gl.get_error() != glow::NO_ERROR {}
        let result = self.render_inner(scene, w, h);
        saved.put_back(&self.gl, self.flavour, self.vao.is_some());
        result.map(|tex| (tex, w as u32, h as u32))
    }

    unsafe fn render_inner(&mut self, scene: &Scene, w: i32, h: i32) -> Result<glow::Texture, String> {
        self.sized(w, h)?;
        if let Some(vao) = self.vao {
            self.gl.bind_vertex_array(Some(vao));
        } else {
            // Without vertex arrays the attributes are shared with Slint's renderer, which sets
            // its own again before it draws: only 0 is read here.
            for i in 1..4 {
                self.gl.disable_vertex_attrib_array(i);
            }
        }
        self.upload(scene);
        let mut layers = std::mem::take(&mut self.layers);
        scene.layers_into(h as usize, &mut layers);
        let gl = &self.gl;
        let (acc, ga, gb, out) = (self.acc.as_ref().unwrap(), self.glow_a.as_ref().unwrap(), self.glow_b.as_ref().unwrap(), self.out.as_ref().unwrap());
        gl.disable(glow::SCISSOR_TEST);
        gl.disable(glow::DEPTH_TEST);
        gl.disable(glow::STENCIL_TEST);
        gl.disable(glow::CULL_FACE);
        gl.color_mask(true, true, true, true);

        // 1. The points.
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(acc.fbo));
        gl.viewport(0, 0, w, h);
        gl.clear_color(0.0, 0.0, 0.0, 0.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.enable(glow::BLEND);
        gl.blend_func_separate(glow::ONE, glow::ONE, glow::ONE, glow::ONE);
        gl.blend_equation_separate(glow::FUNC_ADD, glow::FUNC_ADD);
        if self.flavour != Flavour::Es3 {
            gl.enable(glow::PROGRAM_POINT_SIZE);
        }
        if self.flavour == Flavour::Gl21 {
            gl.enable(POINT_SPRITE);
        }
        let p = &self.points;
        gl.use_program(Some(p.id));
        self.attribute(self.vbo);
        gl.uniform_2_f32(p.at("u_size"), w as f32, h as f32);
        let (_, per) = scene.shape();
        for l in &layers {
            let (sprite, radius) = if l.small {
                (2.0, 1.0)
            } else {
                // A sprite as large as the dot, if the GPU draws one that large.
                let r = l.radius.min((self.max_sprite - 2.0) / 2.0);
                ((2.0 * r.ceil() + 2.0).min(self.max_sprite), r)
            };
            // The same light if the dot had to be made smaller.
            let k = if l.small { 1.0 } else { (l.radius / radius).powi(2) } / ONE;
            gl.uniform_2_f32(p.at("u_k"), l.kc, l.ks);
            gl.uniform_1_f32(p.at("u_sprite"), sprite);
            gl.uniform_1_f32(p.at("u_radius"), radius);
            gl.uniform_1_f32(p.at("u_small"), if l.small { 1.0 } else { 0.0 });
            gl.uniform_3_f32(p.at("u_col"), l.col[0] * k, l.col[1] * k, l.col[2] * k);
            gl.draw_arrays(glow::POINTS, (l.child * per) as i32, l.count.min(per) as i32);
        }
        gl.disable(glow::BLEND);
        self.attribute(self.quad);
        let cell = glow_cell(h as usize) as i32;

        // 2. The glow.
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(ga.fbo));
        gl.viewport(0, 0, ga.w, ga.h);
        if scene.glow() {
            let d = &self.down;
            gl.use_program(Some(d.id));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(acc.tex));
            gl.uniform_1_i32(d.at("u_src"), 0);
            gl.uniform_1_f32(d.at("u_cell"), cell as f32);
            gl.uniform_2_f32(d.at("u_src_size"), w as f32, h as f32);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            let b = &self.blur;
            gl.use_program(Some(b.id));
            gl.uniform_1_i32(b.at("u_src"), 0);
            gl.uniform_2_f32(b.at("u_size"), ga.w as f32, ga.h as f32);
            for _ in 0..2 {
                for (src, dst, dir) in [(ga, gb, (1.0, 0.0)), (gb, ga, (0.0, 1.0))] {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(dst.fbo));
                    gl.bind_texture(glow::TEXTURE_2D, Some(src.tex));
                    gl.uniform_2_f32(b.at("u_dir"), dir.0, dir.1);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
            }
        } else {
            gl.clear(glow::COLOR_BUFFER_BIT);
        }

        // 3. Backdrop, light and glow, into the picture.
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(out.fbo));
        gl.viewport(0, 0, w, h);
        let c = &self.compose;
        gl.use_program(Some(c.id));
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(acc.tex));
        gl.active_texture(glow::TEXTURE1);
        gl.bind_texture(glow::TEXTURE_2D, Some(ga.tex));
        gl.uniform_1_i32(c.at("u_acc"), 0);
        gl.uniform_1_i32(c.at("u_glow"), 1);
        gl.uniform_2_f32(c.at("u_glow_size"), ga.w as f32, ga.h as f32);
        gl.uniform_1_f32(c.at("u_cell"), cell as f32);
        // As the CPU's glow: each cell's sum through two 3 × 3 box sums, times BLOOM / (cell² · 81).
        gl.uniform_1_f32(c.at("u_glow_k"), BLOOM / (cell * cell) as f32 / 81.0);
        gl.uniform_2_f32(c.at("u_size"), w as f32, h as f32);
        let (top, bottom) = scene.backdrop();
        gl.uniform_3_f32(c.at("u_top"), top.0, top.1, top.2);
        gl.uniform_3_f32(c.at("u_bottom"), bottom.0, bottom.1, bottom.2);
        gl.uniform_1_f32(c.at("u_clip"), SOFT_CLIP);
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
        let err = gl.get_error();
        self.layers = layers;
        if err != glow::NO_ERROR {
            return Err(format!("GL error {err:#x}"));
        }
        Ok(self.out.as_ref().unwrap().tex)
    }

    /// Let go of everything (in its context, current).
    pub unsafe fn destroy(mut self) {
        for t in [self.acc.take(), self.glow_a.take(), self.glow_b.take(), self.out.take()] {
            self.drop_target(t);
        }
        let gl = &self.gl;
        for p in [&self.points, &self.down, &self.blur, &self.compose] {
            gl.delete_program(p.id);
        }
        if let Some(vao) = self.vao {
            gl.delete_vertex_array(vao);
        }
        gl.delete_buffer(self.vbo);
        gl.delete_buffer(self.quad);
    }

    /// Read the picture back (tests): RGBA, top row first.
    #[cfg(test)]
    pub unsafe fn read(&self) -> Vec<u8> {
        let out = self.out.as_ref().unwrap();
        let gl = &self.gl;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(out.fbo));
        let mut px = vec![0u8; (out.w * out.h * 4) as usize];
        gl.read_pixels(0, 0, out.w, out.h, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut px)));
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        // GL's rows go up from the bottom.
        let row = (out.w * 4) as usize;
        px.chunks_exact(row).rev().flatten().copied().collect()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::orbits::scene::{Input, Rgb, Settings};
    use khronos_egl as egl;

    /// The contexts Slint gets: OpenGL ES asked for as 2.0 (Linux; drivers give the newest they
    /// have), OpenGL 3.2 core, and OpenGL 2.1 (as macOS gives; here a compatibility context,
    /// drawn the 2.1 way).
    #[derive(Clone, Copy, Debug)]
    enum Kind {
        Es,
        Core,
        Legacy,
    }

    /// A context of `kind` with no surface, or why there is none.
    fn context(kind: Kind) -> Result<(glow::Context, Box<dyn std::any::Any>), String> {
        let lib = unsafe { egl::DynamicInstance::<egl::EGL1_4>::load_required() }.map_err(|e| format!("no libEGL: {e}"))?;
        const PLATFORM_SURFACELESS_MESA: egl::Enum = 0x31DD;
        let display = unsafe {
            let get: Option<extern "system" fn(egl::Enum, *mut std::ffi::c_void, *const egl::Attrib) -> egl::EGLDisplay> =
                lib.get_proc_address("eglGetPlatformDisplay").map(|f| std::mem::transmute(f));
            match get {
                Some(get) => {
                    let d = get(PLATFORM_SURFACELESS_MESA, std::ptr::null_mut(), [egl::ATTRIB_NONE].as_ptr());
                    if d.is_null() { None } else { Some(egl::Display::from_ptr(d)) }
                }
                None => None,
            }
        }
        .or_else(|| unsafe { lib.get_display(egl::DEFAULT_DISPLAY) })
        .ok_or("no EGL display")?;
        lib.initialize(display).map_err(|e| format!("EGL: {e}"))?;
        let es = matches!(kind, Kind::Es);
        lib.bind_api(if es { egl::OPENGL_ES_API } else { egl::OPENGL_API }).map_err(|e| format!("EGL API: {e}"))?;
        let renderable = if es { egl::OPENGL_ES2_BIT } else { egl::OPENGL_BIT };
        let config = lib
            .choose_first_config(display, &[egl::SURFACE_TYPE, egl::PBUFFER_BIT, egl::RENDERABLE_TYPE, renderable, egl::NONE])
            .map_err(|e| e.to_string())?
            .ok_or("no EGL config")?;
        const CONTEXT_OPENGL_PROFILE_MASK: egl::Int = 0x30FD;
        const CONTEXT_OPENGL_CORE_PROFILE_BIT: egl::Int = 1;
        const CONTEXT_OPENGL_COMPATIBILITY_PROFILE_BIT: egl::Int = 2;
        let attributes: &[egl::Int] = match kind {
            Kind::Es => &[egl::CONTEXT_MAJOR_VERSION, 2, egl::NONE],
            Kind::Core => &[egl::CONTEXT_MAJOR_VERSION, 3, egl::CONTEXT_MINOR_VERSION, 2, CONTEXT_OPENGL_PROFILE_MASK, CONTEXT_OPENGL_CORE_PROFILE_BIT, egl::NONE],
            Kind::Legacy => &[egl::CONTEXT_MAJOR_VERSION, 2, egl::CONTEXT_MINOR_VERSION, 1, CONTEXT_OPENGL_PROFILE_MASK, CONTEXT_OPENGL_COMPATIBILITY_PROFILE_BIT, egl::NONE],
        };
        let ctx = lib
            .create_context(display, config, None, attributes)
            .map_err(|e| format!("EGL context: {e}"))?;
        lib.make_current(display, None, None, Some(ctx)).map_err(|e| format!("EGL current: {e}"))?;
        let gl = unsafe { glow::Context::from_loader_function(|name| lib.get_proc_address(name).map_or(std::ptr::null(), |f| f as *const _)) };
        Ok((gl, Box::new(lib)))
    }

    /// Something like music: a few tones, louder and softer.
    fn music(t: usize) -> Vec<f32> {
        (0..crate::orbits::spectrum::N)
            .map(|i| {
                let x = i as f32 / 48_000.0;
                let beat = if t % 30 < 8 { 1.0 } else { 0.4 };
                beat * (0.5 * (x * 80.0 * std::f32::consts::TAU).sin() + 0.2 * (x * 440.0 * std::f32::consts::TAU).sin() + 0.1 * (x * 3000.0 * std::f32::consts::TAU).sin())
            })
            .collect()
    }

    fn step(s: &mut Scene, t: usize) {
        let m = music(t);
        let input = Input { playing: true, samples: Some((&m, 48_000)), accent: Rgb(0.9, 0.3, 0.2), bg: Rgb(0.2, 0.1, 0.3), deep: Rgb(0.05, 0.05, 0.1), ahead: None, hold: false };
        s.step(1.0 / 60.0, &input);
    }

    fn scene(seed: u64) -> Scene {
        let mut s = Scene::with(seed, Settings::default());
        for t in 0..400 {
            step(&mut s, t);
        }
        s
    }

    /// Mean of each channel over blocks of `k` × `k`.
    fn blocks(px: &[u8], w: usize, h: usize, k: usize) -> Vec<f32> {
        let (bw, bh) = (w / k, h / k);
        let mut out = vec![0f32; bw * bh * 3];
        for y in 0..bh * k {
            for x in 0..bw * k {
                for c in 0..3 {
                    out[((y / k) * bw + x / k) * 3 + c] += px[(y * w + x) * 4 + c] as f32 / (k * k) as f32;
                }
            }
        }
        out
    }

    #[test]
    fn the_gpu_draws_what_the_cpu_draws() {
        for kind in [Kind::Es, Kind::Core, Kind::Legacy] {
            let (gl, _lib) = match context(kind) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("{kind:?} skipped: {e}");
                    continue;
                }
            };
            let r = match kind {
                Kind::Legacy => unsafe { Renderer::with(gl, Flavour::Gl21) },
                _ => unsafe { Renderer::new(gl) },
            };
            let r = r.unwrap_or_else(|e| panic!("{kind:?}: the GPU path starts: {e}"));
            eprintln!("{kind:?}: {:?}", r.flavour());
            compare(r);
        }
    }

    fn compare(mut r: Renderer) {
        for &(w, h) in &[(640usize, 400usize), (1280, 800)] {
            let mut s = scene(7);
            let mut cpu = vec![0u8; w * h * 4];
            s.draw(&mut cpu, w, h);
            // Slint's state, as it might be, is left as it was.
            unsafe {
                let gl = &r.gl;
                gl.enable(glow::SCISSOR_TEST);
                gl.enable(glow::BLEND);
                gl.blend_func_separate(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA, glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
                gl.viewport(1, 2, 3, 4);
                gl.active_texture(glow::TEXTURE0 + 1);
            }
            unsafe { r.render(&s, w as u32, h as u32) }.expect("drawn");
            unsafe {
                let gl = &r.gl;
                let mut viewport = [0; 4];
                gl.get_parameter_i32_slice(glow::VIEWPORT, &mut viewport);
                assert_eq!(viewport, [1, 2, 3, 4]);
                assert!(gl.is_enabled(glow::SCISSOR_TEST) && gl.is_enabled(glow::BLEND));
                assert_eq!(gl.get_parameter_i32(glow::BLEND_SRC_RGB) as u32, glow::SRC_ALPHA);
                assert_eq!(gl.get_parameter_i32(glow::BLEND_DST_RGB) as u32, glow::ONE_MINUS_SRC_ALPHA);
                assert_eq!(gl.get_parameter_i32(glow::ACTIVE_TEXTURE) as u32, glow::TEXTURE0 + 1);
                assert_eq!(gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING), None);
                assert_eq!(gl.get_parameter_program(glow::CURRENT_PROGRAM), None);
                gl.disable(glow::SCISSOR_TEST);
                gl.disable(glow::BLEND);
                assert_eq!(gl.get_error(), glow::NO_ERROR);
            }
            let gpu = unsafe { r.read() };
            // Point by point the two differ (a sprite's pixel against the CPU's rounding), so
            // compare what the eye sees: 8 × 8 blocks, and the whole picture's light.
            let (a, b) = (blocks(&cpu, w, h, 8), blocks(&gpu, w, h, 8));
            let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
            let diff: Vec<f32> = a.iter().zip(&b).map(|(x, y)| (x - y).abs()).collect();
            let mut sorted = diff.clone();
            sorted.sort_by(|x, y| x.partial_cmp(y).unwrap());
            let p99 = sorted[sorted.len() * 99 / 100];
            eprintln!("{w}x{h}: mean CPU {:.2} GPU {:.2}; block difference mean {:.2}, 99% under {:.2}", mean(&a), mean(&b), mean(&diff), p99);
            if let Some(dir) = std::env::var_os("MEDU_ORBITS_PNG") {
                for (name, px) in [("cpu", &cpu), ("gpu", &gpu)] {
                    let path = std::path::Path::new(&dir).join(format!("orbits-{name}-{w}x{h}.png"));
                    image::save_buffer(&path, px, w as u32, h as u32, image::ColorType::Rgba8).unwrap();
                }
            }
            assert!((mean(&a) - mean(&b)).abs() < 1.5, "overall light");
            assert!(mean(&diff) < 2.0 && p99 < 12.0, "blocks");
            // The corners: the backdrop alone, top and bottom (within the dither).
            for (x, y) in [(2, 2), (w - 3, h - 3)] {
                for c in 0..3 {
                    let (p, q) = (cpu[(y * w + x) * 4 + c] as i32, gpu[(y * w + x) * 4 + c] as i32);
                    assert!((p - q).abs() <= 2, "backdrop at {x},{y}: {p} vs {q}");
                }
            }
        }
        unsafe { r.destroy() };
    }

    /// The GPU's cost at a Retina-sized view (`cargo test --release gpu_frame_cost -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn gpu_frame_cost() {
        let (gl, _lib) = context(Kind::Es).expect("an EGL context");
        let mut r = unsafe { Renderer::new(gl) }.unwrap();
        let (w, h) = (2880u32, 1800u32);
        let mut s = scene(3);
        let finish = |r: &Renderer| unsafe { r.gl.finish() };
        unsafe { r.render(&s, w, h) }.unwrap();
        finish(&r);
        let n = 120;
        let t = std::time::Instant::now();
        for t in 0..n {
            step(&mut s, t);
            unsafe { r.render(&s, w, h) }.unwrap();
            finish(&r);
        }
        let each = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
        eprintln!("GPU {w}x{h}: {each:.2} ms a frame (step + draw + finish), {}", unsafe { r.gl.get_parameter_string(glow::RENDERER) });
        unsafe { r.destroy() };
    }
}
