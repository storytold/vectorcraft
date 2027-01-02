//! Previews under each choice of Preferences › Appearance of Black › On Screen, and in other color settings than those
//! in force when they are drawn.

use std::sync::Arc;

use craft::host::queue::Cancel;
use craft::ui::primitives::textures::{LoadedPicture, ThumbRender};
use egui::Color32;
use vectorcraft_color::cms::{self, Cms, ColorSettings};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::process_setting::Setter;
use vectorcraft_doc::{Appearance, ColorMode, Document, Node};

/// Pure CMYK black, which a preview shows as RGB black or in its ink's color.
pub fn pure_black() -> Paint {
    Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0))
}

/// Cyan ink, which has another color in [`uncalibrated`] than in the default color settings.
pub fn cyan() -> Paint {
    Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))
}

/// The default color settings with uncalibrated CMYK.
pub fn uncalibrated() -> Arc<Cms> {
    Arc::new(Cms::new(&ColorSettings { cmyk: cms::DEVICE_CMYK.into(), ..Default::default() }).unwrap())
}

/// A CMYK document of 20 × 20 pt that a square of [`pure_black`] covers.
pub fn page() -> Document {
    page_of(pure_black())
}

/// A CMYK document of 20 × 20 pt that a square of `fill` covers.
fn page_of(fill: Paint) -> Document {
    let mut doc = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
    let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0));
    let square = Node::path(doc.alloc_id(), square, Appearance::basic(fill, Paint::None, 0.0));
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, square).unwrap();
    doc
}

/// Makes previews show pure black as RGB black (`rich`) or in its ink's color, as the preference does. The choice is the
/// whole process's: a caller runs in a process of its own ([`super::in_own_process`]).
pub fn choose(rich: bool) {
    vectorcraft_render::set_rich_black_on_screen_by(rich, Setter::unique());
}

/// Checks that a picture follows the choice. `ask` gives the picture's version, and the picture or the job that draws
/// it, with [`pure_black`] in its middle. It is asked under both choices and under the first one again. Each picture
/// shows the black of the choice it was asked under, also when its job runs after the next change, and the other choice
/// gives another version. A caller runs in a process of its own, as for [`choose`].
pub fn assert_followed<V: PartialEq + std::fmt::Debug>(mut ask: impl FnMut() -> (V, ThumbRender)) {
    let asked = [true, false, true].map(|rich| {
        choose(rich);
        ask()
    });
    let [rich, accurate, again] = asked.map(|(version, picture)| (version, middle(picture)));
    assert_eq!(rich.1, Color32::BLACK, "RGB black");
    let [r, g, b, a] = accurate.1.to_array();
    assert!(r.min(g).min(b) > 10 && a == 255, "the dark gray of the ink: {:?}", accurate.1);
    assert_ne!(accurate.0, rich.0, "the other choice draws the picture again");
    assert_eq!(again, rich, "the first choice shows the first picture");
}

/// Checks that a picture that a job draws shows its colors as in the color settings in force when it was asked for.
/// `ask` gives the job for the picture of a document that [`cyan`] covers.
pub fn assert_colors_kept(ask: impl Fn(&Arc<Document>) -> ThumbRender) {
    let doc = Arc::new(page_of(cyan()));
    let shown = cms::with_active(uncalibrated(), || middle(ask(&doc)));
    let asked = cms::with_active(uncalibrated(), || ask(&doc));
    assert_eq!(middle(asked), shown, "the color settings it was asked for in");
    assert_ne!(middle(ask(&doc)), shown, "the settings in force now show another color");
}

/// The pixel in the middle of `picture`, which is drawn here when it is a job.
fn middle(picture: ThumbRender) -> Color32 {
    let image = match picture {
        ThumbRender::Ready(image) => image,
        ThumbRender::Later(job) => match job(&Cancel::new()) {
            Ok(LoadedPicture::Image(image)) => image,
            _ => panic!("the job draws the picture"),
        },
        _ => panic!("there is a picture"),
    };
    let [width, height] = image.size;
    image.pixels[height / 2 * width + width / 2]
}
