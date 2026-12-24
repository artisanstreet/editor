use aqua::images::{DecodedImage, ImageAssets, ImageHandle};
use aqua_core::{DisplayItem, NodeId, Point, Rect, Transform2D, image::ImageFit, media_layer};
use aqua_ui::{
    element::{Canvas, Element},
    style::{Length, Style},
};
use artisan_api::daemon::{Appearance, Extra, Finish, Pearl, Shape};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    rc::{Rc, Weak},
};

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Pose {
    pub lean: f32,
    pub lift: f32,
    pub squash: f32,
    pub shift: f32,
    pub turn: f32,
    pub blink: f32,
}

#[derive(Debug)]
struct Portrait {
    shape: Shape,
    pearl: Pearl,
    atlas: ImageHandle,
    pose: Cell<Pose>,
    nodes: RefCell<HashSet<NodeId>>,
}

thread_local! {
    static CURRENT:RefCell<Weak<Portrait>>=RefCell::default();
}

#[derive(Default, Debug)]
pub struct Studio(Option<Rc<Portrait>>);

impl Studio {
    pub fn bind(
        &mut self,
        assets: &ImageAssets,
        look: Option<Appearance>,
    ) -> Result<(), aqua::images::ImageAssetError> {
        let next = look.map(|look| (look.shape, look.pearl));
        if self
            .0
            .as_ref()
            .map(|portrait| (portrait.shape, portrait.pearl))
            != next
        {
            self.0 = None;
            if let Some((shape, pearl)) = next {
                let bytes: &[u8] = match shape {
                    Shape::Wisp => include_bytes!("../../../../assets/daemon/0.png"),
                    Shape::Orb => include_bytes!("../../../../assets/daemon/1.png"),
                    Shape::Bloom => include_bytes!("../../../../assets/daemon/2.png"),
                    Shape::Squircle => include_bytes!("../../../../assets/daemon/3.png"),
                    Shape::Pebble => include_bytes!("../../../../assets/daemon/4.png"),
                    Shape::Heart => include_bytes!("../../../../assets/daemon/5.png"),
                    Shape::Kitten => include_bytes!("../../../../assets/daemon/6.png"),
                    Shape::Star => include_bytes!("../../../../assets/daemon/7.png"),
                    Shape::Cloud => include_bytes!("../../../../assets/daemon/8.png"),
                    Shape::Pear => include_bytes!("../../../../assets/daemon/9.png"),
                    Shape::Gem => include_bytes!("../../../../assets/daemon/10.png"),
                    Shape::Drop => include_bytes!("../../../../assets/daemon/11.png"),
                };
                let mut pixels = image::load_from_memory(bytes)
                    .expect("invariant: bundled avatar atlas is PNG")
                    .to_rgba8();
                tint(&mut pixels, pearl);
                let decoded =
                    DecodedImage::from_rgba(pixels.width(), pixels.height(), pixels.into_raw())
                        .expect("invariant: atlas has four channels");
                self.0 = Some(Rc::new(Portrait {
                    shape,
                    pearl,
                    atlas: assets.insert(decoded)?,
                    pose: Cell::default(),
                    nodes: RefCell::default(),
                }));
            }
        }
        CURRENT.with(|slot| {
            *slot.borrow_mut() = self.0.as_ref().map_or_else(Weak::new, Rc::downgrade);
        });
        Ok(())
    }

    pub fn animate(&self, app: &mut aqua::UiApp, pose: Pose) -> bool {
        let Some(portrait) = &self.0 else {
            return false;
        };
        if portrait.pose.replace(pose) == pose {
            return false;
        }
        let mut nodes = portrait.nodes.borrow_mut();
        nodes.retain(|&node| app.tree_mut().get_mut(node).is_some());
        !nodes.is_empty()
    }
}

pub fn view(look: Appearance, size: f32) -> Element {
    let portrait = CURRENT.with(|slot| slot.borrow().upgrade());
    let observe = portrait.clone();
    Canvas::new()
        .style(
            Style::new()
                .width(Length::Px(size))
                .height(Length::Px(size))
                .flex_shrink(0.),
        )
        .on_observe(move |_, node| {
            if let Some(p) = &observe {
                p.nodes.borrow_mut().insert(node);
            }
        })
        .on_paint(move |bounds| {
            portrait
                .as_ref()
                .map_or_else(Vec::new, |p| draw(p, bounds, look))
        })
        .build()
        .exclude_from_hit_testing()
}

fn tint(atlas: &mut image::RgbaImage, pearl: Pearl) {
    let edge = atlas.width() / 5;
    for y in 5 * edge..6 * edge {
        for x in 0..edge {
            let mut base = *atlas.get_pixel(x + edge, y);
            let first = atlas.get_pixel(x + 2 * edge, y);
            let second = atlas.get_pixel(x + 3 * edge, y);
            for i in 0..3 {
                let a = u32::from(first[i].saturating_sub(base[i])) * u32::from(pearl.0[i]);
                let b = u32::from(second[i].saturating_sub(base[i])) * u32::from(pearl.1[i]);
                base[i] = (u32::from(base[i]) + (a + b + 68) / 136).min(255) as u8;
            }
            atlas.put_pixel(x + 4 * edge, y, base);
        }
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "the atlas holds five columns and six rows"
)]
fn draw(p: &Portrait, bounds: Rect, look: Appearance) -> Vec<DisplayItem> {
    let pose = p.pose.get();
    let c = bounds.center();
    let size = bounds.w;
    let (scale, lift) = match look.extra {
        Extra::None | Extra::Orbit => (1., 0.),
        Extra::Crown => (2.18 / 2.44, 0.151 / 2.44),
        Extra::Wings => (2.18 / 2.72, 0.),
        Extra::Antenna => (2.18 / 2.63, 0.132 / 2.63),
        Extra::Sprout => (2.18 / 2.46, 0.17 / 2.46),
    };
    let image = |index: usize| {
        let x = (index % 5) as f32;
        let y = (index / 5) as f32;
        DisplayItem::Image {
            bounds,
            layer: media_layer(p.atlas.id()),
            fit: ImageFit::Fill,
            position: Point::new(0.5, 0.5),
            source: Rect::from_edges(x / 5., y / 6., (x + 1.) / 5., (y + 1.) / 6.),
            opacity: 1.,
            rounded_clip: 0.,
        }
    };
    let centered = |x, y| {
        Transform2D::translate(-c.x, -c.y)
            .then(Transform2D::scale(x, y))
            .then(Transform2D::translate(c.x, c.y))
    };
    let body = centered(
        pose.squash.mul_add(0.6, 1.) * pose.turn.cos().abs().max(0.64),
        1. - pose.squash,
    )
    .then(Transform2D::rotate_about(c, pose.lean))
    .then(Transform2D::translate(
        size * pose.shift,
        size * pose.squash.mul_add(0.28, -pose.lift),
    ));
    let mut layers = vec![
        DisplayItem::PushTransform(body),
        DisplayItem::PushTransform(
            centered(scale, scale).then(Transform2D::translate(0., size * lift)),
        ),
        image(if look.finish == Finish::Custom {
            29
        } else {
            look.finish as usize
        }),
    ];
    if pose.turn.cos() > 0. {
        layers.push(DisplayItem::PushTransform(
            centered(pose.turn.cos(), pose.blink.mul_add(-0.94, 1.)).then(Transform2D::translate(
                size * pose.lean.mul_add(0.12, pose.turn.sin() * 0.24),
                0.,
            )),
        ));
        layers.push(image(15 + look.eyes as usize));
        layers.push(DisplayItem::PopTransform);
    }
    layers.push(DisplayItem::PopTransform);
    if look.extra != Extra::None {
        layers.push(image(20 + look.extra as usize));
    }
    layers.push(DisplayItem::PopTransform);
    layers
}
