//! Icon danh mục cho menu — port y hệt core/canvas/menuIcons.js.
//!
//! Mỗi icon vẽ trong không gian 64×64 rồi scale về `size` quanh tâm
//! (center_x, center_y), giống hệt JS (translate + scale(size/64)).
//! Chip nền: bo góc 16 (không gian 64), fill màu 13%, viền 48%.

use crate::theme::*;
use tiny_skia::{LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

pub const CATEGORY_ICON_SLUGS: &[&str] = &[
    "info", "public", "music", "game", "tools", "test", "anti", "manager", "admin", "mybot",
    "hidden",
];

fn style_color(slug: &str) -> Rgba {
    match slug {
        "info" => Rgba::from_hex("#ffd166", 1.0),
        "public" => Rgba::from_hex("#5dd6e8", 1.0),
        "music" => Rgba::from_hex("#ff7a9c", 1.0),
        "game" => Rgba::from_hex("#ffb454", 1.0),
        "tools" => Rgba::from_hex("#63d7ba", 1.0),
        "test" => Rgba::from_hex("#a99bff", 1.0),
        "anti" => Rgba::from_hex("#ff7884", 1.0),
        "manager" => Rgba::from_hex("#75b8ff", 1.0),
        "admin" => Rgba::from_hex("#e8c56d", 1.0),
        "mybot" => Rgba::from_hex("#70d8f2", 1.0),
        "hidden" => Rgba::from_hex("#aab8d0", 1.0),
        _ => Rgba::from_hex("#75cbd8", 1.0),
    }
}

/// Bút vẽ icon: mọi tọa độ nhập theo không gian 64×64, tự scale về pixel.
struct Pen {
    ox: f32,
    oy: f32,
    sc: f32,
}

impl Pen {
    fn pt(&self, x: f32, y: f32) -> (f32, f32) {
        (self.ox + x * self.sc, self.oy + y * self.sc)
    }
    fn w(&self, v: f32) -> f32 {
        (v * self.sc).max(0.5)
    }
    fn stroke(&self, pm: &mut Pixmap, path: &tiny_skia::Path, color: Rgba, width: f32) {
        let mut p = Paint::default();
        p.set_color(color.color());
        p.anti_alias = true;
        let st = Stroke {
            width: self.w(width),
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Default::default()
        };
        pm.stroke_path(path, &p, &st, Transform::identity(), None);
    }
    fn fill(&self, pm: &mut Pixmap, path: &tiny_skia::Path, color: Rgba) {
        let mut p = Paint::default();
        p.set_color(color.color());
        p.anti_alias = true;
        pm.fill_path(path, &p, tiny_skia::FillRule::Winding, Transform::identity(), None);
    }
    fn line(&self, pm: &mut Pixmap, x1: f32, y1: f32, x2: f32, y2: f32, color: Rgba, width: f32) {
        let (a, b) = (self.pt(x1, y1), self.pt(x2, y2));
        let mut pb = PathBuilder::new();
        pb.move_to(a.0, a.1);
        pb.line_to(b.0, b.1);
        if let Some(path) = pb.finish() {
            self.stroke(pm, &path, color, width);
        }
    }
    fn circle(&self, pm: &mut Pixmap, cx: f32, cy: f32, r: f32, color: Rgba, width: f32) {
        let (c, _) = (self.pt(cx, cy), 0.0);
        if let Some(path) = circle_path(c.0, c.1, r * self.sc) {
            self.stroke(pm, &path, color, width);
        }
    }
    fn circle_fill(&self, pm: &mut Pixmap, cx: f32, cy: f32, r: f32, color: Rgba) {
        let (c, _) = (self.pt(cx, cy), 0.0);
        if let Some(path) = circle_path(c.0, c.1, r * self.sc) {
            self.fill(pm, &path, color);
        }
    }
    fn arc(&self, pm: &mut Pixmap, cx: f32, cy: f32, r: f32, a0: f32, a1: f32, color: Rgba, width: f32) {
        let (c, _) = (self.pt(cx, cy), 0.0);
        if let Some(path) = arc_path(c.0, c.1, r * self.sc, a0, a1) {
            self.stroke(pm, &path, color, width);
        }
    }
    fn ellipse(&self, pm: &mut Pixmap, cx: f32, cy: f32, rx: f32, ry: f32, color: Rgba, width: f32) {
        let (c, _) = (self.pt(cx, cy), 0.0);
        if let Some(path) = ellipse_path(c.0, c.1, rx * self.sc, ry * self.sc) {
            self.stroke(pm, &path, color, width);
        }
    }
    fn ellipse_fill(&self, pm: &mut Pixmap, cx: f32, cy: f32, rx: f32, ry: f32, rot: f32, color: Rgba) {
        let (c, _) = (self.pt(cx, cy), 0.0);
        if let Some(path) = rotated_ellipse_path(c.0, c.1, rx * self.sc, ry * self.sc, rot) {
            self.fill(pm, &path, color);
        }
    }
    fn round_rect(&self, pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: Rgba, width: f32) {
        let (p, _) = (self.pt(x, y), 0.0);
        if let Some(path) = round_rect_path(p.0, p.1, w * self.sc, h * self.sc, r * self.sc) {
            self.stroke(pm, &path, color, width);
        }
    }
    fn round_rect_fill(&self, pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: Rgba) {
        let (p, _) = (self.pt(x, y), 0.0);
        if let Some(path) = round_rect_path(p.0, p.1, w * self.sc, h * self.sc, r * self.sc) {
            self.fill(pm, &path, color);
        }
    }
}

/// Ellipse xoay (góc radian) bằng 4 cung bezier — dùng cho đầu nốt nhạc.
fn rotated_ellipse_path(cx: f32, cy: f32, rx: f32, ry: f32, rot: f32) -> Option<tiny_skia::Path> {
    if rx <= 0.0 || ry <= 0.0 {
        return None;
    }
    let k = 0.552_284_75f32;
    let (co, si) = (rot.cos(), rot.sin());
    let map = |x: f32, y: f32| (cx + x * co - y * si, cy + x * si + y * co);
    let mut pb = PathBuilder::new();
    let (p0, c1, c2, p1) = (
        map(rx, 0.0),
        map(rx, ry * k),
        map(rx * k, ry),
        map(0.0, ry),
    );
    pb.move_to(p0.0, p0.1);
    pb.cubic_to(c1.0, c1.1, c2.0, c2.1, p1.0, p1.1);
    let (c1, c2, p1) = (
        map(-rx * k, ry),
        map(-rx, ry * k),
        map(-rx, 0.0),
    );
    pb.cubic_to(c1.0, c1.1, c2.0, c2.1, p1.0, p1.1);
    let (c1, c2, p1) = (
        map(-rx, -ry * k),
        map(-rx * k, -ry),
        map(0.0, -ry),
    );
    pb.cubic_to(c1.0, c1.1, c2.0, c2.1, p1.0, p1.1);
    let (c1, c2, p1) = (
        map(rx * k, -ry),
        map(rx, -ry * k),
        map(rx, 0.0),
    );
    pb.cubic_to(c1.0, c1.1, c2.0, c2.1, p1.0, p1.1);
    pb.close();
    pb.finish()
}

fn draw_info(pen: &Pen, pm: &mut Pixmap, color: Rgba) {
    pen.circle(pm, 32.0, 32.0, 18.0, color, 3.3);
    pen.circle_fill(pm, 32.0, 22.0, 2.2, color);
    pen.line(pm, 32.0, 29.0, 32.0, 43.0, color, 3.3);
}

fn draw_public(pen: &Pen, pm: &mut Pixmap, color: Rgba) {
    pen.circle(pm, 32.0, 32.0, 19.0, color, 3.3);
    pen.ellipse(pm, 32.0, 32.0, 8.5, 19.0, color, 3.3);
    pen.ellipse(pm, 32.0, 32.0, 18.5, 7.5, color, 3.3);
    pen.line(pm, 14.0, 32.0, 50.0, 32.0, color, 3.3);
}

fn draw_music(pen: &Pen, pm: &mut Pixmap, color: Rgba) {
    pen.line(pm, 36.0, 14.0, 48.0, 11.0, color, 3.3);
    pen.line(pm, 48.0, 11.0, 48.0, 39.0, color, 3.3);
    pen.line(pm, 36.0, 18.0, 48.0, 15.0, color, 3.3);
    pen.ellipse_fill(pm, 27.0, 43.0, 8.0, 5.5, -0.35, color);
    pen.line(pm, 36.0, 14.0, 36.0, 43.0, color, 3.3);
    pen.ellipse_fill(pm, 43.0, 40.0, 8.0, 5.5, -0.35, color);
}

fn draw_game(pen: &Pen, pm: &mut Pixmap, color: Rgba) {
    // Thân tay cầm: đường cong quadratic như JS.
    let mut pb = PathBuilder::new();
    let (a, _) = (pen.pt(18.0, 22.0), 0.0);
    pb.move_to(a.0, a.1);
    let q = |pb: &mut PathBuilder, pen: &Pen, cx: f32, cy: f32, x: f32, y: f32| {
        let (c, e) = (pen.pt(cx, cy), pen.pt(x, y));
        pb.quad_to(c.0, c.1, e.0, e.1);
    };
    q(&mut pb, pen, 22.0, 17.0, 29.0, 17.0);
    let (e, _) = (pen.pt(43.0, 17.0), 0.0);
    pb.line_to(e.0, e.1);
    q(&mut pb, pen, 51.0, 17.0, 54.0, 25.0);
    let (e, _) = (pen.pt(57.0, 40.0), 0.0);
    pb.line_to(e.0, e.1);
    q(&mut pb, pen, 59.0, 49.0, 51.0, 49.0);
    q(&mut pb, pen, 47.0, 49.0, 42.0, 41.0);
    let (e, _) = (pen.pt(22.0, 41.0), 0.0);
    pb.line_to(e.0, e.1);
    q(&mut pb, pen, 17.0, 50.0, 10.0, 48.0);
    q(&mut pb, pen, 5.0, 46.0, 7.0, 39.0);
    let (e, _) = (pen.pt(11.0, 27.0), 0.0);
    pb.line_to(e.0, e.1);
    q(&mut pb, pen, 13.0, 22.0, 18.0, 22.0);
    pb.close();
    if let Some(path) = pb.finish() {
        pen.stroke(pm, &path, color, 3.3);
    }
    // D-pad.
    pen.line(pm, 19.0, 27.0, 19.0, 37.0, color, 3.3);
    pen.line(pm, 14.0, 32.0, 24.0, 32.0, color, 3.3);
    // 2 nút tròn.
    pen.circle_fill(pm, 42.0, 28.0, 2.6, color);
    pen.circle_fill(pm, 48.0, 35.0, 2.6, color);
}

fn draw_tools(pen: &Pen, pm: &mut Pixmap, color: Rgba) {
    let mut pb = PathBuilder::new();
    let (a, _) = (pen.pt(39.0, 16.0), 0.0);
    pb.move_to(a.0, a.1);
    let q = |pb: &mut PathBuilder, pen: &Pen, cx: f32, cy: f32, x: f32, y: f32| {
        let (c, e) = (pen.pt(cx, cy), pen.pt(x, y));
        pb.quad_to(c.0, c.1, e.0, e.1);
    };
    q(&mut pb, pen, 48.0, 9.0, 55.0, 17.0);
    let (e, _) = (pen.pt(47.0, 25.0), 0.0);
    pb.line_to(e.0, e.1);
    let (e, _) = (pen.pt(42.0, 20.0), 0.0);
    pb.line_to(e.0, e.1);
    let (e, _) = (pen.pt(34.0, 28.0), 0.0);
    pb.line_to(e.0, e.1);
    if let Some(path) = pb.finish() {
        pen.stroke(pm, &path, color, 3.3);
    }
    pen.line(pm, 34.0, 28.0, 18.0, 44.0, color, 3.3);
    pen.circle(pm, 15.0, 47.0, 5.5, color, 3.3);
    pen.line(pm, 18.0, 44.0, 22.0, 48.0, color, 3.3);
}

fn draw_test(pen: &Pen, pm: &mut Pixmap, color: Rgba) {
    pen.round_rect(pm, 17.0, 13.0, 31.0, 40.0, 5.0, color, 3.3);
    pen.line(pm, 25.0, 13.0, 25.0, 10.0, color, 3.3);
    pen.line(pm, 25.0, 10.0, 40.0, 10.0, color, 3.3);
    pen.line(pm, 40.0, 10.0, 40.0, 13.0, color, 3.3);
    for y in [25.0, 36.0, 47.0] {
        pen.round_rect(pm, 23.0, y - 3.0, 5.0, 5.0, 1.0, color, 3.3);
        pen.line(pm, 33.0, y, 43.0, y, color, 3.3);
    }
    // Dấu tick ở dòng giữa.
    pen.line(pm, 24.0, 36.0, 26.0, 38.0, color, 3.3);
    pen.line(pm, 26.0, 38.0, 30.0, 33.0, color, 3.3);
}

fn draw_anti(pen: &Pen, pm: &mut Pixmap, color: Rgba) {
    let mut pb = PathBuilder::new();
    let (a, _) = (pen.pt(32.0, 11.0), 0.0);
    pb.move_to(a.0, a.1);
    let l = |pb: &mut PathBuilder, pen: &Pen, x: f32, y: f32| {
        let (e, _) = (pen.pt(x, y), 0.0);
        pb.line_to(e.0, e.1);
    };
    l(&mut pb, pen, 51.0, 18.0);
    l(&mut pb, pen, 49.0, 37.0);
    let q = |pb: &mut PathBuilder, pen: &Pen, cx: f32, cy: f32, x: f32, y: f32| {
        let (c, e) = (pen.pt(cx, cy), pen.pt(x, y));
        pb.quad_to(c.0, c.1, e.0, e.1);
    };
    q(&mut pb, pen, 47.0, 48.0, 32.0, 55.0);
    q(&mut pb, pen, 17.0, 48.0, 15.0, 37.0);
    l(&mut pb, pen, 13.0, 18.0);
    pb.close();
    if let Some(path) = pb.finish() {
        pen.stroke(pm, &path, color, 3.3);
    }
    // Dấu tick.
    pen.line(pm, 23.0, 32.0, 29.0, 38.0, color, 3.3);
    pen.line(pm, 29.0, 38.0, 42.0, 24.0, color, 3.3);
}

fn draw_manager(pen: &Pen, pm: &mut Pixmap, color: Rgba) {
    pen.arc(pm, 25.0, 25.0, 7.0, std::f32::consts::PI, 0.0, color, 3.3);
    pen.arc(pm, 43.0, 27.0, 6.0, std::f32::consts::PI, 0.0, color, 3.3);
    // Vai người 1.
    let mut pb = PathBuilder::new();
    let (a, _) = (pen.pt(12.0, 49.0), 0.0);
    pb.move_to(a.0, a.1);
    let q = |pb: &mut PathBuilder, pen: &Pen, cx: f32, cy: f32, x: f32, y: f32| {
        let (c, e) = (pen.pt(cx, cy), pen.pt(x, y));
        pb.quad_to(c.0, c.1, e.0, e.1);
    };
    q(&mut pb, pen, 13.0, 37.0, 25.0, 37.0);
    q(&mut pb, pen, 37.0, 37.0, 38.0, 49.0);
    if let Some(path) = pb.finish() {
        pen.stroke(pm, &path, color, 3.3);
    }
    // Vai người 2.
    let mut pb = PathBuilder::new();
    let (a, _) = (pen.pt(38.0, 42.0), 0.0);
    pb.move_to(a.0, a.1);
    q(&mut pb, pen, 49.0, 39.0, 53.0, 49.0);
    if let Some(path) = pb.finish() {
        pen.stroke(pm, &path, color, 3.3);
    }
}

fn draw_admin(pen: &Pen, pm: &mut Pixmap, color: Rgba) {
    // Khiên.
    let mut pb = PathBuilder::new();
    let (a, _) = (pen.pt(32.0, 10.0), 0.0);
    pb.move_to(a.0, a.1);
    let l = |pb: &mut PathBuilder, pen: &Pen, x: f32, y: f32| {
        let (e, _) = (pen.pt(x, y), 0.0);
        pb.line_to(e.0, e.1);
    };
    l(&mut pb, pen, 51.0, 17.0);
    l(&mut pb, pen, 49.0, 36.0);
    let q = |pb: &mut PathBuilder, pen: &Pen, cx: f32, cy: f32, x: f32, y: f32| {
        let (c, e) = (pen.pt(cx, cy), pen.pt(x, y));
        pb.quad_to(c.0, c.1, e.0, e.1);
    };
    q(&mut pb, pen, 46.0, 49.0, 32.0, 56.0);
    q(&mut pb, pen, 18.0, 49.0, 15.0, 36.0);
    l(&mut pb, pen, 13.0, 17.0);
    pb.close();
    if let Some(path) = pb.finish() {
        pen.stroke(pm, &path, color, 3.3);
    }
    // Vương miện.
    let mut pb = PathBuilder::new();
    let (a, _) = (pen.pt(22.0, 34.0), 0.0);
    pb.move_to(a.0, a.1);
    l(&mut pb, pen, 19.0, 25.0);
    l(&mut pb, pen, 27.0, 30.0);
    l(&mut pb, pen, 32.0, 21.0);
    l(&mut pb, pen, 37.0, 30.0);
    l(&mut pb, pen, 45.0, 25.0);
    l(&mut pb, pen, 42.0, 34.0);
    pb.close();
    if let Some(path) = pb.finish() {
        pen.stroke(pm, &path, color, 3.3);
    }
    pen.line(pm, 23.0, 39.0, 41.0, 39.0, color, 3.3);
}

fn draw_mybot(pen: &Pen, pm: &mut Pixmap, color: Rgba) {
    pen.line(pm, 32.0, 13.0, 32.0, 19.0, color, 3.3);
    pen.circle(pm, 32.0, 10.0, 3.0, color, 3.3);
    pen.round_rect(pm, 13.0, 20.0, 38.0, 31.0, 8.0, color, 3.3);
    pen.circle_fill(pm, 24.0, 33.0, 2.5, color);
    pen.circle_fill(pm, 40.0, 33.0, 2.5, color);
    pen.line(pm, 24.0, 43.0, 40.0, 43.0, color, 3.3);
    pen.line(pm, 8.0, 30.0, 13.0, 30.0, color, 3.3);
    pen.line(pm, 51.0, 30.0, 56.0, 30.0, color, 3.3);
}

fn draw_hidden(pen: &Pen, pm: &mut Pixmap, color: Rgba) {
    let mut pb = PathBuilder::new();
    let (a, _) = (pen.pt(10.0, 32.0), 0.0);
    pb.move_to(a.0, a.1);
    let q = |pb: &mut PathBuilder, pen: &Pen, cx: f32, cy: f32, x: f32, y: f32| {
        let (c, e) = (pen.pt(cx, cy), pen.pt(x, y));
        pb.quad_to(c.0, c.1, e.0, e.1);
    };
    q(&mut pb, pen, 32.0, 12.0, 54.0, 32.0);
    q(&mut pb, pen, 32.0, 52.0, 10.0, 32.0);
    if let Some(path) = pb.finish() {
        pen.stroke(pm, &path, color, 3.3);
    }
    pen.circle(pm, 32.0, 32.0, 7.0, color, 3.3);
    pen.line(pm, 15.0, 49.0, 49.0, 15.0, color, 3.3);
}

fn draw_folder(pen: &Pen, pm: &mut Pixmap, color: Rgba) {
    pen.round_rect(pm, 11.0, 22.0, 42.0, 30.0, 6.0, color, 3.3);
    pen.line(pm, 11.0, 26.0, 11.0, 18.0, color, 3.3);
    pen.line(pm, 11.0, 18.0, 28.0, 18.0, color, 3.3);
    pen.line(pm, 28.0, 18.0, 33.0, 23.0, color, 3.3);
    pen.line(pm, 33.0, 23.0, 49.0, 23.0, color, 3.3);
}

/// Vẽ icon danh mục — port JS drawCategoryIcon.
/// Trả false nếu size không hợp lệ (như JS).
pub fn draw_category_icon(
    pm: &mut Pixmap,
    slug: &str,
    center_x: f32,
    center_y: f32,
    size: f32,
) -> bool {
    if !size.is_finite() || size <= 0.0 {
        return false;
    }
    let key = slug.trim().to_lowercase();
    let color = style_color(&key);
    let pen = Pen {
        ox: center_x - size / 2.0,
        oy: center_y - size / 2.0,
        sc: size / 64.0,
    };
    // Chip nền bo góc.
    pen.round_rect_fill(pm, 4.0, 4.0, 56.0, 56.0, 16.0, color.a(0.13));
    pen.round_rect(pm, 4.0, 4.0, 56.0, 56.0, 16.0, color.a(0.48), 1.25);
    match key.as_str() {
        "info" => draw_info(&pen, pm, color),
        "public" => draw_public(&pen, pm, color),
        "music" => draw_music(&pen, pm, color),
        "game" => draw_game(&pen, pm, color),
        "tools" => draw_tools(&pen, pm, color),
        "test" => draw_test(&pen, pm, color),
        "anti" => draw_anti(&pen, pm, color),
        "manager" => draw_manager(&pen, pm, color),
        "admin" => draw_admin(&pen, pm, color),
        "mybot" => draw_mybot(&pen, pm, color),
        "hidden" => draw_hidden(&pen, pm, color),
        _ => draw_folder(&pen, pm, color),
    }
    true
}
