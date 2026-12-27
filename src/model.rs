//! Reading TF2's own item models, and a small software renderer to show them.
//! The models come from the player's TF2 install, so nothing is bundled.

use crate::vpk::GameFiles;
use crate::vtf;
use std::collections::HashMap;
use std::sync::Mutex;
use image::{Rgba, RgbaImage};

type V3 = [f32; 3];

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V3, k: f32) -> V3 {
    a.map(|v| v * k)
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: V3) -> V3 {
    let l = dot(a, a).sqrt();
    if l > 1e-9 { mul(a, 1.0 / l) } else { [0.0; 3] }
}

#[derive(Clone, Copy)]
struct Vertex {
    pos: V3,
    normal: V3,
    uv: [f32; 2],
}

struct Mesh {
    triangles: Vec<[Vertex; 3]>,
    /// `None` is the surface the player's picture goes on.
    texture: Option<RgbaImage>,
}

pub struct Model {
    meshes: Vec<Mesh>,
    /// The sphere to fit in view: the whole item, or just the part with the
    /// picture when that's a small piece of it, like the top of the sign.
    center: V3,
    radius: f32,
    /// Camera axes that look straight at the picture, the right way up.
    right: V3,
    up: V3,
    toward: V3,
}

/// The nine classes, in the game's own order.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Class {
    Scout,
    Soldier,
    Pyro,
    Demoman,
    Heavy,
    Engineer,
    Medic,
    Sniper,
    Spy,
}

impl Class {
    pub const ALL: [Class; 9] = [
        Class::Scout,
        Class::Soldier,
        Class::Pyro,
        Class::Demoman,
        Class::Heavy,
        Class::Engineer,
        Class::Medic,
        Class::Sniper,
        Class::Spy,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Class::Scout => "Scout",
            Class::Soldier => "Soldier",
            Class::Pyro => "Pyro",
            Class::Demoman => "Demoman",
            Class::Heavy => "Heavy",
            Class::Engineer => "Engineer",
            Class::Medic => "Medic",
            Class::Sniper => "Sniper",
            Class::Spy => "Spy",
        }
    }

    /// The class's own model, without an extension.
    fn body(self) -> String {
        format!("models/player/{}", self.id())
    }

    /// The name TF2's files use.
    fn id(self) -> &'static str {
        match self {
            Class::Scout => "scout",
            Class::Soldier => "soldier",
            Class::Pyro => "pyro",
            Class::Demoman => "demo",
            Class::Heavy => "heavy",
            Class::Engineer => "engineer",
            Class::Medic => "medic",
            Class::Sniper => "sniper",
            Class::Spy => "spy",
        }
    }
}

/// Where a bone sits: the matrix that takes a model's points into its space.
/// Each row is three rotation terms and a shift.
#[derive(Clone, Copy)]
struct Bone([[f32; 4]; 3]);

impl Bone {
    fn turn_in(&self, v: V3) -> V3 {
        self.0.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
    }

    fn enter(&self, p: V3) -> V3 {
        add(self.turn_in(p), self.0.map(|r| r[3]))
    }

    /// The rotation undone, which for a rotation is its transpose.
    fn turn_out(&self, v: V3) -> V3 {
        std::array::from_fn(|c| (0..3).map(|r| self.0[r][c] * v[r]).sum())
    }

    fn leave(&self, p: V3) -> V3 {
        self.turn_out(sub(p, self.0.map(|r| r[3])))
    }
}

/// Finds a bone by name in a `.mdl` file.
fn pose_to_bone(mdl: &[u8], name: &str) -> Option<Bone> {
    let mdl = Bytes(mdl);
    let (count, first) = (mdl.int(156)?, mdl.int(160)?);
    for i in 0..count.min(512) {
        let at = first + i * 216;
        if mdl.string(mdl.rel(at, at)?)?.eq_ignore_ascii_case(name) {
            let mut rows = [[0.0; 4]; 3];
            for (r, row) in rows.iter_mut().enumerate() {
                for (c, v) in row.iter_mut().enumerate() {
                    *v = mdl.float(at + 96 + (r * 4 + c) * 4)?;
                }
            }
            return Some(Bone(rows));
        }
    }
    None
}

/// The smallest ball, more or less, that holds every point.
fn sphere(points: &[V3]) -> (V3, f32) {
    let low = points.iter().fold([f32::MAX; 3], |a, p| [a[0].min(p[0]), a[1].min(p[1]), a[2].min(p[2])]);
    let high = points.iter().fold([f32::MIN; 3], |a, p| [a[0].max(p[0]), a[1].max(p[1]), a[2].max(p[2])]);
    let center = mul(add(low, high), 0.5);
    let far = points.iter().map(|&p| dot(sub(p, center), sub(p, center))).fold(0.0, f32::max);
    (center, far.sqrt())
}

/// How many buttons show each quarter of the picture. A button is a set of
/// triangles that touch, and it shows the quarter most of its picture is in.
fn quarters(meshes: &[Mesh]) -> [usize; 4] {
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let faces: Vec<_> = meshes.iter().filter(|m| m.texture.is_none()).flat_map(|m| &m.triangles).collect();
    let mut parent: Vec<usize> = (0..faces.len()).collect();
    let mut seen = HashMap::new();
    for (i, face) in faces.iter().enumerate() {
        for v in face.iter() {
            let first = *seen.entry(v.pos.map(|p| (p * 100.0).round() as i32)).or_insert(i);
            let (a, b) = (root(&mut parent, i), root(&mut parent, first));
            parent[a] = b;
        }
    }
    let mut areas: HashMap<usize, [f32; 4]> = HashMap::new();
    for (i, face) in faces.iter().enumerate() {
        let [a, b, c] = face.map(|v| v.uv);
        let area = ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs();
        let middle = [0, 1].map(|d| ((a[d] + b[d] + c[d]) / 3.0).rem_euclid(1.0));
        let quarter = usize::from(middle[0] >= 0.5) + 2 * usize::from(middle[1] >= 0.5);
        areas.entry(root(&mut parent, i)).or_default()[quarter] += area;
    }
    let mut count = [0; 4];
    for area in areas.values() {
        count[(0..4).max_by(|&a, &b| area[a].total_cmp(&area[b])).unwrap_or(0)] += 1;
    }
    count
}

/// Bounds-checked little-endian reads.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn get<const N: usize>(&self, at: usize) -> Option<[u8; N]> {
        self.0.get(at..at.checked_add(N)?)?.try_into().ok()
    }
    /// A 32-bit count or offset.
    fn int(&self, at: usize) -> Option<usize> {
        usize::try_from(i32::from_le_bytes(self.get(at)?)).ok()
    }
    /// An offset stored relative to `base`, which can point backwards.
    fn rel(&self, base: usize, at: usize) -> Option<usize> {
        base.checked_add_signed(i32::from_le_bytes(self.get(at)?) as isize)
    }
    fn short(&self, at: usize) -> Option<usize> {
        Some(u16::from_le_bytes(self.get(at)?) as usize)
    }
    fn float(&self, at: usize) -> Option<f32> {
        Some(f32::from_le_bytes(self.get(at)?))
    }
    fn string(&self, at: usize) -> Option<String> {
        let rest = self.0.get(at..)?;
        let end = rest.iter().position(|&b| b == 0)?;
        Some(String::from_utf8_lossy(&rest[..end]).into_owned())
    }
}

fn vertices(vvd: &Bytes) -> Option<Vec<Vertex>> {
    if vvd.get(0)? != *b"IDSV" {
        return None;
    }
    let count = vvd.int(16)?; // everything the most detailed version needs
    let (fixups, fixup_at, start) = (vvd.int(48)?, vvd.int(52)?, vvd.int(56)?);
    let read = |i: usize| -> Option<Vertex> {
        let at = start + i * 48 + 16;
        let f = |n: usize| vvd.float(at + n * 4);
        Some(Vertex { pos: [f(0)?, f(1)?, f(2)?], normal: [f(3)?, f(4)?, f(5)?], uv: [f(6)?, f(7)?] })
    };
    if fixups == 0 {
        return (0..count).map(read).collect();
    }
    let mut out = Vec::new();
    for i in 0..fixups {
        let at = fixup_at + i * 12;
        let (first, n) = (vvd.int(at + 4)?, vvd.int(at + 8)?);
        for v in first..first.checked_add(n)? {
            out.push(read(v)?);
        }
    }
    Some(out)
}

/// The value of a `"key" "value"` line in a material file.
fn material_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut parts = line.split('"').map(str::trim).filter(|s| !s.is_empty());
        parts.next().filter(|k| k.eq_ignore_ascii_case(key))?;
        parts.next().map(|v| v.replace('\\', "/").trim_end_matches(".vtf").to_string())
    })
}

impl Model {
    /// `path` has no extension, for example `models/.../c_picket`.
    pub fn load(files: &GameFiles, path: &str) -> Option<Self> {
        Self::frame(Self::meshes(files, path)?)
    }

    /// The buttons of a Flair! as `class` wears them, on that class's body,
    /// plus how many buttons show each quarter of the picture (top left, top
    /// right, bottom left, bottom right). Without the body's files the
    /// buttons are shown on their own.
    pub fn load_flair(files: &GameFiles, class: Class) -> Option<(Self, [usize; 4])> {
        // TF2 has a set of buttons for each class, already in place.
        let buttons = Self::meshes(files, &format!("models/player/items/all_class/flair_{}", class.id()))?;
        let shown = quarters(&buttons);
        let mut model = Self::frame(buttons)?;
        if let Some(body) = Self::meshes(files, &class.body()) {
            model.wear(body);
        }
        Some((model, shown))
    }

    /// The Photo Badge or Clan Pride on `class`. TF2 has one model of each,
    /// and pins it to a bone every class has. Without the body's files the
    /// item is shown on its own.
    pub fn load_pinned(files: &GameFiles, path: &str, class: Class) -> Option<Self> {
        let mut meshes = Self::meshes(files, path)?;
        let bone = |path: &str| pose_to_bone(&files.read(&format!("{path}.mdl"))?, "medal_bone");
        let worn = bone(path).zip(bone(&class.body())).zip(Self::meshes(files, &class.body()));
        let Some(((item, wearer), body)) = worn else {
            return Self::frame(meshes);
        };
        for v in meshes.iter_mut().flat_map(|m| &mut m.triangles).flatten() {
            // Into the bone's space as the item knows it, then back out of it
            // as the wearer's skeleton places it.
            v.pos = wearer.leave(item.enter(v.pos));
            v.normal = wearer.turn_out(item.turn_in(v.normal));
        }
        let mut model = Self::frame(meshes)?;
        model.wear(body);
        Some(model)
    }

    /// Stands the wearer upright and looks at them from the side the picture
    /// is on, far enough back to see where it's pinned.
    fn wear(&mut self, body: Vec<Mesh>) {
        let points: Vec<V3> = self.pictured().flat_map(|t| t.map(|v| v.pos)).collect();
        let (center, radius) = sphere(&points);
        let flat = [self.toward[0], 0.0, self.toward[2].max(0.0)];
        self.toward = if dot(flat, flat) > 0.04 { norm(flat) } else { [0.0, 0.0, 1.0] };
        self.up = [0.0, 1.0, 0.0];
        self.right = cross(self.up, self.toward);
        self.center = center;
        self.radius = (radius * 1.5).max(19.0);
        self.meshes.extend(body);
    }

    /// The triangles the picture goes on.
    fn pictured(&self) -> impl Iterator<Item = &[Vertex; 3]> {
        self.meshes.iter().filter(|m| m.texture.is_none()).flat_map(|m| &m.triangles)
    }

    fn meshes(files: &GameFiles, path: &str) -> Option<Vec<Mesh>> {
        let (mdl, vvd, vtx) = (
            files.read(&format!("{path}.mdl"))?,
            files.read(&format!("{path}.vvd"))?,
            files.read(&format!("{path}.dx90.vtx"))?,
        );
        let (mdl, vvd, vtx) = (Bytes(&mdl), Bytes(&vvd), Bytes(&vtx));
        if mdl.get(0)? != *b"IDST" {
            return None;
        }
        let verts = vertices(&vvd)?;

        let folders: Vec<String> = (0..mdl.int(212)?)
            .filter_map(|i| mdl.string(mdl.int(mdl.int(216)? + i * 4)?))
            .collect();
        let skins = mdl.int(228)?;
        let texture_for = |material: usize| -> Option<Option<RgbaImage>> {
            // The first skin is the RED or neutral one.
            let index = mdl.short(skins + material * 2).unwrap_or(material);
            let at = mdl.int(208)? + index * 64;
            let name = mdl.string(mdl.rel(at, at)?)?;
            let vmt = folders.iter().find_map(|f| {
                files.read(&format!("materials/{f}{name}.vmt").replace('\\', "/").replace("//", "/"))
            })?;
            let vmt = String::from_utf8_lossy(&vmt);
            if vmt.to_lowercase().contains("customsteamimageonmodel") {
                return Some(None);
            }
            let base = material_value(&vmt, "$basetexture")?;
            Some(Some(vtf::decode(&files.read(&format!("materials/{base}.vtf"))?)?))
        };

        let mut meshes = Vec::new();
        let (parts, parts_at, vtx_parts) = (mdl.int(232)?, mdl.int(236)?, vtx.int(32)?);
        for p in 0..parts {
            let part = parts_at + p * 16;
            let vtx_part = vtx_parts + p * 8;
            if mdl.int(part + 4)? == 0 {
                continue;
            }
            // Only the first choice of each body part, at full detail.
            let model = mdl.rel(part, part + 12)?;
            let vtx_model = vtx.rel(vtx_part, vtx_part + 4)?;
            let lod = vtx.rel(vtx_model, vtx_model + 4)?;
            let first_vertex = mdl.int(model + 84)? / 48;
            for m in 0..mdl.int(model + 72)? {
                let mesh = mdl.rel(model, model + 76)? + m * 116;
                let base = first_vertex + mdl.int(mesh + 12)?;
                let vtx_mesh = vtx.rel(lod, lod + 4)? + m * 9;
                let mut triangles = Vec::new();
                for g in 0..vtx.int(vtx_mesh)? {
                    let group = vtx.rel(vtx_mesh, vtx_mesh + 4)? + g * 25;
                    let (vert_at, index_at) = (vtx.rel(group, group + 4)?, vtx.rel(group, group + 12)?);
                    let corner = |i: usize| -> Option<Vertex> {
                        let local = vtx.short(index_at + i * 2)?;
                        verts.get(base + vtx.short(vert_at + local * 9 + 4)?).copied()
                    };
                    for s in 0..vtx.int(group + 16)? {
                        let strip = vtx.rel(group, group + 20)? + s * 27;
                        let (count, first) = (vtx.int(strip)?, vtx.int(strip + 4)?);
                        let is_list = vtx.get::<1>(strip + 18)?[0] & 1 != 0;
                        if is_list {
                            for t in (first..first + count).step_by(3) {
                                triangles.push([corner(t)?, corner(t + 1)?, corner(t + 2)?]);
                            }
                        } else {
                            for (n, t) in (first..(first + count).saturating_sub(2)).enumerate() {
                                let (a, b) = if n % 2 == 0 { (t, t + 1) } else { (t + 1, t) };
                                triangles.push([corner(a)?, corner(b)?, corner(t + 2)?]);
                            }
                        }
                    }
                }
                let gray = || Some(RgbaImage::from_pixel(1, 1, Rgba([140, 134, 126, 255])));
                let texture = texture_for(mdl.int(mesh)?).unwrap_or_else(gray);
                meshes.push(Mesh { triangles, texture });
            }
        }
        Some(meshes)
    }

    /// Works out where to look from, based on which way the picture faces.
    fn frame(meshes: Vec<Mesh>) -> Option<Self> {
        let picture: Vec<_> = meshes.iter().filter(|m| m.texture.is_none()).flat_map(|m| &m.triangles).collect();
        if picture.is_empty() {
            return None;
        }
        // Signs have a picture on both sides, so averaging every face would
        // cancel out. Start from one face and gather those that agree with it.
        // Weigh faces by how much of the picture they show, because the plain
        // backs of badges and buttons use only a speck of it.
        let facing = |t: &[Vertex; 3]| -> (V3, f32) {
            let average = add(add(t[0].normal, t[1].normal), t[2].normal);
            let [a, b, c] = t.map(|v| v.uv);
            (norm(average), ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs())
        };
        let faces: Vec<_> = picture.iter().map(|t| facing(t)).collect();
        let sum_near = |dir: V3| {
            faces.iter().filter(|(n, _)| dot(*n, dir) > 0.5).fold([0.0; 3], |s, (n, a)| add(s, mul(*n, *a)))
        };
        let toward = faces
            .iter()
            .step_by((faces.len() / 64).max(1))
            .map(|(n, _)| sum_near(*n))
            .max_by(|a, b| dot(*a, *a).total_cmp(&dot(*b, *b)))?;
        let toward = norm(toward);
        // "Up" is the direction the picture's v coordinate decreases in.
        let mut up = [0.0; 3];
        for (t, (n, area)) in picture.iter().zip(&faces) {
            let (e1, e2) = (sub(t[1].pos, t[0].pos), sub(t[2].pos, t[0].pos));
            let (u1, v1) = (t[1].uv[0] - t[0].uv[0], t[1].uv[1] - t[0].uv[1]);
            let (u2, v2) = (t[2].uv[0] - t[0].uv[0], t[2].uv[1] - t[0].uv[1]);
            let det = u1 * v2 - u2 * v1;
            if det.abs() > 1e-9 && dot(*n, toward) > 0.5 {
                let down = mul(sub(mul(e2, u1), mul(e1, u2)), 1.0 / det);
                up = sub(up, mul(norm(down), *area));
            }
        }
        up = norm(sub(up, mul(toward, dot(up, toward))));
        if up == [0.0; 3] {
            up = norm(cross(toward, [1.0, 0.3, 0.1]));
        }
        let all: Vec<V3> = meshes.iter().flat_map(|m| &m.triangles).flatten().map(|v| v.pos).collect();
        // Only what faces the viewer: some buttons are pinned on the far side.
        let front: Vec<V3> = picture
            .iter()
            .zip(&faces)
            .filter(|(_, (n, area))| dot(*n, toward) > 0.5 && *area > 1e-5)
            .flat_map(|(t, _)| t.map(|v| v.pos))
            .collect();
        let (mut center, mut radius) = sphere(&all);
        let (near_center, near_radius) = sphere(&front);
        if near_radius * 1.6 < radius {
            (center, radius) = (near_center, near_radius * 1.6);
        }
        Some(Self { meshes, center, radius: radius.max(1e-3), right: cross(up, toward), up, toward })
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct View {
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
    /// Moves the model within the picture, in model radii.
    pub shift: [f32; 2],
}

fn sample(img: &RgbaImage, u: f32, v: f32) -> [f32; 3] {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let (x, y) = (u.rem_euclid(1.0) * w as f32 - 0.5, v.rem_euclid(1.0) * h as f32 - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let at = |dx: i32, dy: i32| {
        let p = img.get_pixel(
            (x0 as i32 + dx).clamp(0, w - 1) as u32,
            (y0 as i32 + dy).clamp(0, h - 1) as u32,
        );
        [p[0] as f32, p[1] as f32, p[2] as f32]
    };
    let mix = |a: V3, b: V3, t: f32| add(a, mul(sub(b, a), t));
    mix(mix(at(0, 0), at(1, 0), fx), mix(at(0, 1), at(1, 1), fx), fy)
}

/// Draws the model with `picture` on it. The background stays transparent.
pub fn render(model: &Model, picture: &RgbaImage, view: View, w: u32, h: u32) -> RgbaImage {
    // Drawn at double size, then averaged down for smooth edges.
    draw(model, picture, view, w, h, 2)
}

/// A rougher, much quicker `render` for while the model is being moved.
pub fn render_draft(model: &Model, picture: &RgbaImage, view: View, w: u32, h: u32) -> RgbaImage {
    draw(model, picture, view, w, h, 1)
}

/// Rows of the finished image that one thread takes at a time.
const BAND: u32 = 32;

/// One triangle as it lands on screen.
struct Face<'a> {
    /// x, y, and one over the distance.
    p: [V3; 3],
    normal: [V3; 3],
    uv: [[f32; 2]; 3],
    area: f32,
    texture: &'a RgbaImage,
    is_picture: bool,
}

fn draw(model: &Model, picture: &RgbaImage, view: View, w: u32, h: u32, ss: u32) -> RgbaImage {
    let (bw, bh) = (w * ss, h * ss);
    let (sy, cy) = view.yaw.sin_cos();
    let (sp, cp) = view.pitch.sin_cos();
    // Model space to camera space: x right, y up, z toward the viewer.
    let turn = |v: V3| -> V3 {
        let (x, y, z) = (dot(v, model.right), dot(v, model.up), dot(v, model.toward));
        let (x, z) = (x * cy + z * sy, z * cy - x * sy);
        [x, y * cp - z * sp, y * sp + z * cp]
    };
    let distance = 3.2;
    let scale = bw.min(bh) as f32 * 0.5 * view.zoom * distance * 0.95;

    let mut faces = Vec::new();
    for mesh in &model.meshes {
        let (texture, is_picture) = match &mesh.texture {
            Some(t) => (t, false),
            None => (picture, true),
        };
        for tri in &mesh.triangles {
            let mut p = [[0f32; 3]; 3];
            let mut normal = [[0f32; 3]; 3];
            for (i, v) in tri.iter().enumerate() {
                let c = mul(turn(sub(v.pos, model.center)), 1.0 / model.radius);
                let inv = 1.0 / (distance - c[2]).max(0.05);
                p[i] = [
                    bw as f32 * 0.5 + (c[0] + view.shift[0]) * inv * scale,
                    bh as f32 * 0.5 - (c[1] + view.shift[1]) * inv * scale,
                    inv,
                ];
                normal[i] = turn(v.normal);
            }
            let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
            // Source draws clockwise faces only; y points down here.
            if area > 1e-6 {
                faces.push(Face { p, normal, uv: [tri[0].uv, tri[1].uv, tri[2].uv], area, texture, is_picture });
            }
        }
    }

    let mut out = RgbaImage::new(w, h);
    if w == 0 || h == 0 {
        return out;
    }
    // Cut the image into strips and let every core take the next one going.
    let bands = Mutex::new(out.chunks_mut((w * BAND * 4) as usize).enumerate());
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(16);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    // The lock is let go before the strip is drawn.
                    let next = bands.lock().unwrap().next();
                    let Some((i, pixels)) = next else { break };
                    band(&faces, i as u32 * BAND, pixels, w, ss);
                }
            });
        }
    });
    out
}

/// Draws the rows starting at `first_row` into `out`.
fn band(faces: &[Face], first_row: u32, out: &mut [u8], w: u32, ss: u32) {
    let rows = out.len() as u32 / 4 / w;
    let (bw, top, bottom) = (w * ss, first_row * ss, (first_row + rows) * ss);
    let light = norm([-0.35, 0.55, 0.75]);
    let half = norm(add(light, [0.0, 0.0, 1.0]));
    let mut color = vec![[0f32; 4]; (bw * (bottom - top)) as usize];
    let mut depth = vec![f32::MIN; (bw * (bottom - top)) as usize];
    for face in faces {
        let p = &face.p;
        let span = |a: usize, min: u32, max: u32| {
            let lo = p[0][a].min(p[1][a]).min(p[2][a]).floor().max(min as f32) as u32;
            let hi = (p[0][a].max(p[1][a]).max(p[2][a]).ceil().max(0.0) as u32).min(max);
            lo..hi
        };
        for y in span(1, top, bottom) {
            for x in span(0, 0, bw) {
                let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                let edge = |a: V3, b: V3| (b[0] - a[0]) * (fy - a[1]) - (b[1] - a[1]) * (fx - a[0]);
                let b = [edge(p[1], p[2]) / face.area, edge(p[2], p[0]) / face.area, edge(p[0], p[1]) / face.area];
                if b.iter().any(|v| *v < 0.0) {
                    continue;
                }
                let inv = b[0] * p[0][2] + b[1] * p[1][2] + b[2] * p[2][2];
                let at = ((y - top) * bw + x) as usize;
                if inv <= depth[at] {
                    continue;
                }
                depth[at] = inv;
                let k = [0, 1, 2].map(|i| b[i] * p[i][2] / inv);
                let uv = [0, 1].map(|c| (0..3).map(|i| k[i] * face.uv[i][c]).sum::<f32>());
                let normal = norm((0..3).fold([0.0; 3], |s, i| add(s, mul(face.normal[i], k[i]))));
                // Soft wrap-around light, like TF2's own shading.
                let lit = 0.5 + 0.5 * dot(normal, light);
                let shade = 0.42 + 0.66 * lit * lit;
                let shine = dot(normal, half).max(0.0).powi(30) * if face.is_picture { 6.0 } else { 22.0 };
                let c = sample(face.texture, uv[0], uv[1]).map(|v| (v * shade + shine).min(255.0));
                color[at] = [c[0], c[1], c[2], 255.0];
            }
        }
    }
    for (n, pixel) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (n as u32 % w, n as u32 / w);
        let mut sum = [0f32; 4];
        for dy in 0..ss {
            for dx in 0..ss {
                let c = color[((y * ss + dy) * bw + x * ss + dx) as usize];
                (0..4).for_each(|i| sum[i] += c[i]);
            }
        }
        let covered = (sum[3] / 255.0).max(1.0);
        *pixel = [sum[0] / covered, sum[1] / covered, sum[2] / covered, sum[3] / (ss * ss) as f32].map(|v| v as u8);
    }
}
