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

pub fn gear(size: f32, c: Color) -> El {
    stack(
        vec![
            stroke(
                circle_points(size / 2.0, size / 2.0, size * 0.16, 20),
                size,
                2.0,
                c,
            ),
            stroke(
                circle_points(size / 2.0, size / 2.0, size * 0.36, 20),
                size,
                1.5,
                c,
            ),
        ],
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
            points
                .iter()
                .map(|[x, y]| [size * x, size * y])
                .collect(),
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
