//! Vector icons: no font glyphs, every icon-only control gets a label at its call site.

use rune::{canvas_with, el, Color, El, Shape};

fn paint(points: Vec<[f32; 2]>, size: f32, color: Color) -> El {
    canvas_with(move |_, _| Shape::new().fill(points.clone(), color))
        .size(size, size)
        .a11y_hidden()
}

fn stroke(points: Vec<[f32; 2]>, size: f32, width: f32, color: Color) -> El {
    canvas_with(move |_, _| {
        Shape::new().stroke_with(points.clone(), false, width, rune::LineCap::Round, color)
    })
    .size(size, size)
    .a11y_hidden()
}

fn stack(parts: Vec<El>, size: f32) -> El {
    let mut root = el().size(size, size);
    for part in parts {
        root = root.child(part.absolute(0.0, 0.0));
    }
    root.a11y_hidden()
}

pub fn back(size: f32, c: Color) -> El {
    stroke(
        vec![
            [size * 0.62, size * 0.2],
            [size * 0.3, size * 0.5],
            [size * 0.62, size * 0.8],
        ],
        size,
        2.0,
        c,
    )
}

pub fn chevron(size: f32, c: Color) -> El {
    stroke(
        vec![
            [size * 0.35, size * 0.25],
            [size * 0.65, size * 0.5],
            [size * 0.35, size * 0.75],
        ],
        size,
        1.8,
        c,
    )
}

pub fn plus(size: f32, c: Color) -> El {
    stack(
        vec![
            stroke(
                vec![[size * 0.5, size * 0.18], [size * 0.5, size * 0.82]],
                size,
                2.0,
                c,
            ),
            stroke(
                vec![[size * 0.18, size * 0.5], [size * 0.82, size * 0.5]],
                size,
                2.0,
                c,
            ),
        ],
        size,
    )
}

/// The installed app's mark, reduced: a countdown ring around the keyhole shield
/// (`assets/icons/app-icon.svg`), so the tab and the taskbar icon agree.
///
/// `behind` is the fill the icon sits on: the keyhole is punched in it, as in the app icon.
pub fn vault(size: f32, c: Color, behind: Color) -> El {
    let mid = size * 0.5;
    let ring = size * 0.37;
    let width = size * 0.07;
    let track = c.alpha(0.16);
    let arc: Vec<[f32; 2]> = (0..=24)
        .map(|i| {
            let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * 0.75 * i as f32 / 24.0;
            [mid + ring * a.cos(), mid + ring * a.sin()]
        })
        .collect();
    let shield = shield_points(mid, mid, size * 0.3, size * 0.37);
    let keyhole = [mid, mid - size * 0.035];
    let notch = [mid, mid + size * 0.06];
    stack(
        vec![
            canvas_with(move |_, _| {
                let mut shape = Shape::new().stroke_with(
                    circle_points(mid, mid, ring, 40),
                    false,
                    width,
                    rune::LineCap::Round,
                    track,
                );
                shape = shape.stroke_with(arc.clone(), false, width, rune::LineCap::Round, c);
                shape
            })
            .size(size, size)
            .a11y_hidden(),
            paint(shield, size, c),
            stroke(vec![keyhole, notch], size, size * 0.052, behind),
            paint(
                circle_points(keyhole[0], keyhole[1], size * 0.042, 16),
                size,
                behind,
            ),
        ],
        size,
    )
}

/// The installed app's icon as it ships (`assets/icons/app-icon.svg`): the dark tile,
/// the countdown ring and the keyhole shield. Considered artwork rather than a UI glyph,
/// so its colours are fixed instead of theme tokens; use it where the app shows itself,
/// and let the About page and the taskbar agree. For a one-colour tab glyph, use [`vault`].
pub fn app_icon(size: f32) -> El {
    let mid = size * 0.5;
    let ring = size * 0.293;
    let width = size * 0.082;
    let arc: Vec<[f32; 2]> = (0..=28)
        .map(|i| {
            let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * 0.75 * i as f32 / 28.0;
            [mid + ring * a.cos(), mid + ring * a.sin()]
        })
        .collect();
    // The shield sits a hair below the tile's centre, as in the artwork.
    let shield = shield_points(mid, mid + size * 0.008, size * 0.266, size * 0.32);
    let keyhole = [mid, mid - size * 0.0195];
    let notch = [mid, mid + size * 0.040];
    canvas_with(move |_, _| {
        let mut shape = Shape::new().rounded_rect_gradient(
            [0.0, 0.0, size, size],
            size * 0.221,
            rune::ShapeGradient::vertical(icon_color("#15231C"), icon_color("#0A0F0C")),
        );
        shape = shape.stroke_with(
            circle_points(mid, mid, ring, 48),
            false,
            width,
            rune::LineCap::Round,
            icon_color("#22312A"),
        );
        shape = shape.stroke_with(
            arc.clone(),
            false,
            width,
            rune::LineCap::Round,
            icon_color("#42D97F"),
        );
        shape = shape.fill(shield.clone(), icon_color("#F2F6F4"));
        shape = shape.stroke_with(
            vec![keyhole, notch],
            false,
            size * 0.0254,
            rune::LineCap::Round,
            icon_color("#0B0F0D"),
        );
        shape = shape.fill(
            circle_points(keyhole[0], keyhole[1], size * 0.0332, 16),
            icon_color("#0B0F0D"),
        );
        shape
    })
    .size(size, size)
    .a11y_hidden()
}

fn icon_color(spec: &str) -> Color {
    rune::color::hex(spec).expect("icon colour literal")
}

/// A shield outline — eight points following the app mark's silhouette.
fn shield_points(cx: f32, cy: f32, w: f32, h: f32) -> Vec<[f32; 2]> {
    const UNIT: [(f32, f32); 8] = [
        (0.0, -0.5),
        (0.5, -0.317),
        (0.5, -0.024),
        (0.294, 0.415),
        (0.0, 0.5),
        (-0.294, 0.415),
        (-0.5, -0.024),
        (-0.5, -0.317),
    ];
    let mut points: Vec<[f32; 2]> = UNIT.iter().map(|(x, y)| [cx + x * w, cy + y * h]).collect();
    points.push(points[0]);
    points
}

/// Three rails with a knob on each — settings.
pub fn sliders(size: f32, c: Color) -> El {
    let rail = |y: f32, knob: f32| {
        vec![
            stroke(
                vec![[size * 0.14, size * y], [size * 0.86, size * y]],
                size,
                2.0,
                c,
            ),
            paint(
                circle_points(size * knob, size * y, size * 0.09, 16),
                size,
                c,
            ),
        ]
    };
    stack(
        [rail(0.24, 0.62), rail(0.5, 0.36), rail(0.76, 0.56)].concat(),
        size,
    )
}

pub fn shield(size: f32, c: Color) -> El {
    stroke(
        vec![
            [size * 0.5, size * 0.1],
            [size * 0.82, size * 0.25],
            [size * 0.76, size * 0.68],
            [size * 0.5, size * 0.9],
            [size * 0.24, size * 0.68],
            [size * 0.18, size * 0.25],
            [size * 0.5, size * 0.1],
        ],
        size,
        1.6,
        c,
    )
}

pub fn trash(size: f32, c: Color) -> El {
    stack(
        vec![
            stroke(
                vec![
                    [size * 0.22, size * 0.3],
                    [size * 0.78, size * 0.3],
                    [size * 0.7, size * 0.82],
                    [size * 0.3, size * 0.82],
                    [size * 0.22, size * 0.3],
                ],
                size,
                1.6,
                c,
            ),
            stroke(
                vec![[size * 0.4, size * 0.22], [size * 0.6, size * 0.22]],
                size,
                1.6,
                c,
            ),
        ],
        size,
    )
}

/// A pencil — "edit this account".
pub fn pencil(size: f32, c: Color) -> El {
    stroke(
        vec![
            [size * 0.2, size * 0.8],
            [size * 0.24, size * 0.66],
            [size * 0.66, size * 0.24],
            [size * 0.76, size * 0.34],
            [size * 0.34, size * 0.76],
            [size * 0.2, size * 0.8],
        ],
        size,
        1.6,
        c,
    )
}

pub fn dots(size: f32, c: Color) -> El {
    stack(
        vec![
            paint(
                circle_points(size * 0.5, size * 0.22, size * 0.055, 10),
                size,
                c,
            ),
            paint(
                circle_points(size * 0.5, size * 0.5, size * 0.055, 10),
                size,
                c,
            ),
            paint(
                circle_points(size * 0.5, size * 0.78, size * 0.055, 10),
                size,
                c,
            ),
        ],
        size,
    )
}

pub fn check(size: f32, c: Color) -> El {
    stroke(
        vec![
            [size * 0.2, size * 0.52],
            [size * 0.44, size * 0.75],
            [size * 0.82, size * 0.26],
        ],
        size,
        2.2,
        c,
    )
}

pub fn cloud(size: f32, c: Color) -> El {
    stroke(
        vec![
            [size * 0.25, size * 0.68],
            [size * 0.16, size * 0.68],
            [size * 0.16, size * 0.56],
            [size * 0.3, size * 0.54],
            [size * 0.36, size * 0.38],
            [size * 0.58, size * 0.34],
            [size * 0.7, size * 0.48],
            [size * 0.84, size * 0.5],
            [size * 0.84, size * 0.68],
            [size * 0.25, size * 0.68],
        ],
        size,
        1.6,
        c,
    )
}

/// Three finder squares plus a data corner — the shape everyone reads as "scan this".
pub fn qr(size: f32, c: Color) -> El {
    let square = |x: f32, y: f32| {
        stroke(
            vec![
                [size * x, size * y],
                [size * (x + 0.26), size * y],
                [size * (x + 0.26), size * (y + 0.26)],
                [size * x, size * (y + 0.26)],
                [size * x, size * y],
            ],
            size,
            1.6,
            c,
        )
    };
    stack(
        vec![
            square(0.1, 0.1),
            square(0.64, 0.1),
            square(0.1, 0.64),
            stroke(
                vec![[size * 0.66, size * 0.66], [size * 0.9, size * 0.66]],
                size,
                1.6,
                c,
            ),
            stroke(
                vec![[size * 0.66, size * 0.66], [size * 0.66, size * 0.9]],
                size,
                1.6,
                c,
            ),
        ],
        size,
    )
}

/// Four viewfinder corners with a beam across the middle — "point a camera at a code".
/// Distinct from [`qr`], which reads as "here is my code to show you".
pub fn scan(size: f32, c: Color) -> El {
    let corner = |points: [[f32; 2]; 3]| {
        stroke(
            points.iter().map(|[x, y]| [size * x, size * y]).collect(),
            size,
            1.6,
            c,
        )
    };
    stack(
        vec![
            corner([[0.14, 0.34], [0.14, 0.14], [0.34, 0.14]]),
            corner([[0.66, 0.14], [0.86, 0.14], [0.86, 0.34]]),
            corner([[0.86, 0.66], [0.86, 0.86], [0.66, 0.86]]),
            corner([[0.34, 0.86], [0.14, 0.86], [0.14, 0.66]]),
            stroke(
                vec![[size * 0.22, size * 0.5], [size * 0.78, size * 0.5]],
                size,
                1.6,
                c,
            ),
        ],
        size,
    )
}

/// A clipboard with its top clip — "read an image from the clipboard".
pub fn clipboard(size: f32, c: Color) -> El {
    stack(
        vec![
            stroke(
                vec![
                    [size * 0.28, size * 0.24],
                    [size * 0.72, size * 0.24],
                    [size * 0.72, size * 0.86],
                    [size * 0.28, size * 0.86],
                    [size * 0.28, size * 0.24],
                ],
                size,
                1.5,
                c,
            ),
            stroke(
                vec![
                    [size * 0.4, size * 0.14],
                    [size * 0.6, size * 0.14],
                    [size * 0.6, size * 0.3],
                    [size * 0.4, size * 0.3],
                    [size * 0.4, size * 0.14],
                ],
                size,
                1.5,
                c,
            ),
        ],
        size,
    )
}

/// A framed picture with a horizon and a sun — "pick an image file".
pub fn picture(size: f32, c: Color) -> El {
    stack(
        vec![
            stroke(
                vec![
                    [size * 0.14, size * 0.22],
                    [size * 0.86, size * 0.22],
                    [size * 0.86, size * 0.78],
                    [size * 0.14, size * 0.78],
                    [size * 0.14, size * 0.22],
                ],
                size,
                1.5,
                c,
            ),
            stroke(
                vec![
                    [size * 0.22, size * 0.66],
                    [size * 0.42, size * 0.44],
                    [size * 0.56, size * 0.58],
                    [size * 0.66, size * 0.48],
                    [size * 0.8, size * 0.66],
                ],
                size,
                1.5,
                c,
            ),
            paint(
                circle_points(size * 0.68, size * 0.36, size * 0.055, 10),
                size,
                c,
            ),
        ],
        size,
    )
}

/// A camera body with its lens — "scan with the camera".
pub fn camera(size: f32, c: Color) -> El {
    stack(
        vec![
            stroke(
                vec![
                    [size * 0.12, size * 0.32],
                    [size * 0.88, size * 0.32],
                    [size * 0.88, size * 0.8],
                    [size * 0.12, size * 0.8],
                    [size * 0.12, size * 0.32],
                ],
                size,
                1.5,
                c,
            ),
            stroke(
                vec![
                    [size * 0.34, size * 0.32],
                    [size * 0.39, size * 0.2],
                    [size * 0.61, size * 0.2],
                    [size * 0.66, size * 0.32],
                ],
                size,
                1.5,
                c,
            ),
            stroke(
                circle_points(size * 0.5, size * 0.56, size * 0.14, 18),
                size,
                1.5,
                c,
            ),
        ],
        size,
    )
}

/// A monitor on its stand — "scan the screen".
pub fn screen(size: f32, c: Color) -> El {
    stack(
        vec![
            stroke(
                vec![
                    [size * 0.12, size * 0.2],
                    [size * 0.88, size * 0.2],
                    [size * 0.88, size * 0.68],
                    [size * 0.12, size * 0.68],
                    [size * 0.12, size * 0.2],
                ],
                size,
                1.5,
                c,
            ),
            stroke(
                vec![[size * 0.5, size * 0.68], [size * 0.5, size * 0.85]],
                size,
                1.5,
                c,
            ),
            stroke(
                vec![[size * 0.36, size * 0.88], [size * 0.64, size * 0.88]],
                size,
                1.5,
                c,
            ),
        ],
        size,
    )
}

fn circle_points(cx: f32, cy: f32, r: f32, steps: usize) -> Vec<[f32; 2]> {
    (0..=steps)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / steps as f32;
            [cx + r * a.cos(), cy + r * a.sin()]
        })
        .collect()
}
