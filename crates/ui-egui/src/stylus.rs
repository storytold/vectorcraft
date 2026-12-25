//! Which end of the pen is down (#764).
//!
//! The hosts read a pen's pressure, tilt, rotation and end from the system and write them into the
//! framework's [`PenSource`]: from XInput2 on X11 (XWayland included), from the compositor's tablet
//! v2 protocol on native Wayland ([`reading`]), from AppKit on macOS, from each pointer message of
//! a pen on Windows, and from Pointer Events in the web build. The tool host reads the pressure,
//! tilt and rotation from the same source.
//!
//! The source also says which end of the pen moved. Turning the pen to its eraser end selects the
//! Eraser tool, and turning it back to the tip selects the tool used before
//! ([`sync_eraser_tool`]), as the reference app's help describes under "Erase parts of a path
//! using a stylus pen":
//! <https://helpx.adobe.com/illustrator/desktop/draw-shapes-and-paths/modify-paths/erase-parts-of-a-path.html>
//!
//! The web build reports the eraser end only as a press of the pen's eraser button (`button` 5), so
//! in a browser the end changes when the pen presses: a press of the eraser end selects the Eraser
//! before that press, and a press of the tip selects the tool used before.

use craft::behavior::PointerSample;
use craft::ui::InstallSpec;
use craft::ui::runtime::pen::PenSource;

use crate::{Services, VectorcraftApp};

/// The tool the pen's eraser end selects.
const ERASER: &str = "eraser";

/// Gives the host's pen reader to the framework's pointer feed (`spec`) and to the app's
/// [`Services::pen`], which [`sync_eraser_tool`] reads, so both read the same source. With no
/// reader (`None`), neither has a pen.
pub fn share_pen(mut spec: InstallSpec, services: &mut Services, pen: Option<PenSource>) -> InstallSpec {
    services.pen = pen.clone();
    spec.pen = pen;
    spec
}

/// A reading of the framework's tablet readers (the native Wayland reader) as the pointer sample
/// the canvas reads: the pressure, the tilt and barrel rotation in radians, the eraser end and an
/// airbrush pen's finger wheel.
pub fn reading(sample: craft::tablet::Sample) -> PointerSample {
    let mut reading = PointerSample::new(sample.pressure);
    reading.tilt = sample.tilt;
    reading.rotation = sample.rotation;
    reading.eraser = sample.eraser;
    reading.wheel = sample.wheel;
    reading
}

/// Writes each reading of the framework's tablet readers into `pen`, in order: `None` (another
/// pointer, or the pen left) clears the pen. Hosts must publish only the readings whose moves
/// the runtime admits in the same pass; the native Wayland input hook buffers them until then.
pub fn pen_feed(pen: PenSource) -> impl Fn(Option<craft::tablet::Sample>) + Send + Sync + 'static {
    move |sample| pen.set(sample.map(reading))
}

/// What the active tool takes from a pen, as the host is told ([`Services::pen_use`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PenUse {
    /// Any of its readings: the pressure, tilt, bearing, rotation or finger wheel. Also while the
    /// eraser end stands in for a tool, whose tip then has to be seen coming back.
    pub pen: bool,
    /// An airbrush pen's finger wheel.
    pub wheel: bool,
}

/// What decides what the active tool takes from a pen ([`sync_pen_use`]): the active document's uid
/// and revision, its current brush, the tool with its options, and whether the eraser end stands in
/// for another tool.
type PenUseKey = (Option<(u64, u64)>, Option<String>, &'static str, serde_json::Value, bool);

/// The end of the pen the canvas saw last, and the tool the eraser end stands in for
/// ([`sync_eraser_tool`]).
#[derive(Clone, Debug, Default)]
pub(crate) struct PenEnd {
    /// `Some(true)`: the eraser end; `Some(false)`: the tip; `None`: no pen seen yet.
    end: Option<bool>,
    /// The tool that was active when the eraser end selected the Eraser.
    before: Option<&'static str>,
    /// What the host was last told the tool takes, and for which state ([`sync_pen_use`]).
    told: Option<(PenUseKey, PenUse)>,
}

impl PenEnd {
    /// A tool was chosen (the toolbar, a shortcut, a menu, `tool.select`): the tip no longer
    /// brings back the tool from before the eraser end.
    pub(crate) fn forget_tool(&mut self) {
        self.before = None;
    }

    /// The end the pen turned to since the last call (`Some(true)`: the eraser end), or `None`
    /// when it has not turned, or when another pointer moved last. Each turn is reported once.
    fn take_flip(&mut self, pen: Option<&PenSource>) -> Option<bool> {
        let eraser = pen?.current()?.eraser;
        let flipped = self.end.map_or(eraser, |e| e != eraser);
        self.end = Some(eraser);
        flipped.then_some(eraser)
    }
}

/// Select the Eraser tool when the pen turns to its eraser end, and select the tool active before
/// it when the pen turns back to its tip while the Eraser is still active. The Eraser chosen
/// before the eraser end came in stays when the tip comes back. Returns whether the tool changed.
///
/// The canvas calls this once a frame while no press is held and the pointer is in the window, so
/// a turn during a press takes effect after the release, and a turn over another window takes
/// effect when the pointer comes in.
pub(crate) fn sync_eraser_tool(app: &mut VectorcraftApp) -> bool {
    let Some(eraser) = app.pen_end.take_flip(app.services.pen.as_ref()) else { return false };
    let tool = app.session.tool_id();
    if eraser {
        if tool == ERASER {
            return false;
        }
        app.select_tool(ERASER);
        // After `select_tool`, which forgets the tool before.
        let selected = app.session.tool_id() == ERASER;
        app.pen_end.before = selected.then_some(tool);
        selected
    } else {
        match app.pen_end.before.take() {
            Some(before) if tool == ERASER => {
                app.return_to_tool(before);
                app.session.tool_id() == before
            }
            _ => false,
        }
    }
}

/// Tells the host what the active tool takes from a pen ([`crate::Services::pen_use`]): any of its
/// readings, as the Paintbrush, the Blob Brush or the Eraser with a value that varies with the pen
/// and a tool with its pen pressure option on do, and an airbrush pen's finger wheel, as the
/// Paintbrush with a brush on Stylus Wheel and the Blob Brush or the Eraser with a value on it do.
/// The host is told at the first call and then each time the answer changes; the tool is asked again
/// only when the document, its current brush, the tool, its options or whether the eraser end stands
/// in for a tool change.
///
/// [`VectorcraftApp::tick`] calls this once a frame, with no document open too, and the canvas
/// calls it again when the pen's end changes the tool ([`sync_eraser_tool`]).
pub(crate) fn sync_pen_use(app: &mut VectorcraftApp) {
    if app.services.pen_use.is_none() {
        return;
    }
    let st = app.session.active();
    // With no document open there is nothing to draw on, and the tool comes back with the next one.
    let stands_in = st.is_some() && app.pen_end.before.is_some();
    let key = (
        st.map(|s| (s.uid, s.revision)),
        st.and_then(|s| vectorcraft_brush::current(&s.doc)),
        app.session.tool_id(),
        app.session.tool_options(),
        stands_in,
    );
    if app.pen_end.told.as_ref().is_some_and(|(k, _)| *k == key) {
        return;
    }
    let used = PenUse { pen: stands_in || app.session.tool_reads_pen(), wheel: app.session.tool_reads_wheel(app.view_info()) };
    let told = app.pen_end.told.replace((key, used)).map(|(_, u)| u);
    if told != Some(used)
        && let Some(tell) = app.services.pen_use.as_mut()
    {
        tell(used);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft::behavior::PointerSample;
    use vectorcraft_engine::Session;

    fn reading(eraser: bool) -> Option<PointerSample> {
        let mut sample = PointerSample::new(0.0);
        sample.eraser = eraser;
        Some(sample)
    }

    #[test]
    fn turning_the_pen_swaps_to_the_eraser_and_back_after_the_press() {
        let pen = PenSource::default();
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.services.pen = Some(pen.clone());
        app.session.execute("file.new", &serde_json::json!({"width": 800, "height": 600})).unwrap();
        app.select_tool("paintbrush");

        pen.set(reading(false));
        assert!(!sync_eraser_tool(&mut app), "the tip hovers");
        pen.set(reading(true));
        assert!(sync_eraser_tool(&mut app));
        assert_eq!(app.session.tool_id(), ERASER);
        assert!(!sync_eraser_tool(&mut app), "a turn acts once");
        pen.set(reading(false));
        assert!(sync_eraser_tool(&mut app));
        assert_eq!(app.session.tool_id(), "paintbrush", "the tip brings back the tool before");

        // An Eraser chosen before the eraser end came stays when the tip comes back.
        app.select_tool(ERASER);
        pen.set(reading(true));
        assert!(!sync_eraser_tool(&mut app));
        pen.set(reading(false));
        assert!(!sync_eraser_tool(&mut app));
        assert_eq!(app.session.tool_id(), ERASER);

        // A tool chosen while the eraser end stands in cancels the return.
        app.select_tool("paintbrush");
        pen.set(reading(true));
        sync_eraser_tool(&mut app);
        app.select_tool("rectangle");
        pen.set(reading(false));
        assert!(!sync_eraser_tool(&mut app));
        assert_eq!(app.session.tool_id(), "rectangle");
    }

    /// The native Wayland reader's samples reach the pen source with every channel, in order, and
    /// `None` clears the pen.
    #[test]
    fn a_tablet_readers_samples_reach_the_pen_with_every_channel() {
        let pen = PenSource::default();
        let feed = pen_feed(pen.clone());
        let sample = craft::tablet::Sample { pressure: 0.4, tilt: [0.3, -0.2], rotation: 1.25, eraser: true, wheel: Some(0.75) };
        feed(Some(sample));
        let Some(read) = pen.current() else { panic!("the sample reaches the pen") };
        assert_eq!((read.pressure, read.tilt, read.rotation, read.eraser, read.wheel), (0.4, [0.3, -0.2], 1.25, true, Some(0.75)));
        feed(Some(craft::tablet::Sample { pressure: 0.9, ..Default::default() }));
        let read = pen.current().map(|s| (s.pressure, s.eraser, s.wheel));
        assert_eq!(read, Some((0.9, false, None)), "the tip without a wheel");
        feed(None);
        assert!(pen.current().is_none(), "the pen left");
    }

    #[test]
    fn the_pen_the_host_installs_turns_the_tool_to_the_eraser() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let spec = share_pen(craft::ui::testing::install_spec(), &mut app.services, Some(PenSource::default()));
        let Some(installed) = spec.pen else { panic!("the pointer feed reads the host's pen") };
        app.session.execute("file.new", &serde_json::json!({"width": 800, "height": 600})).unwrap();
        app.select_tool("paintbrush");

        installed.set(reading(true));
        assert!(sync_eraser_tool(&mut app), "the eraser end the host reads reaches the canvas");
        assert_eq!(app.session.tool_id(), ERASER);

        let mut services = Services::default();
        let spec = share_pen(craft::ui::testing::install_spec(), &mut services, None);
        assert!(spec.pen.is_none() && services.pen.is_none(), "no reader, no pen");

        let with_pen = craft::ui::testing::install_spec().pen(PenSource::default());
        let spec = share_pen(with_pen, &mut services, None);
        assert!(spec.pen.is_none() && services.pen.is_none(), "no reader clears a pen the spec already had");
    }

    #[test]
    fn the_host_is_told_when_the_tool_starts_and_stops_reading_the_wheel() {
        use serde_json::json;
        let told = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let tell = told.clone();
        app.services.pen_use = Some(Box::new(move |used: PenUse| {
            let mut told: std::cell::RefMut<Vec<bool>> = tell.borrow_mut();
            if told.last() != Some(&used.wheel) {
                told.push(used.wheel);
            }
        }));
        app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        app.select_tool("paintbrush");
        let frame = |app: &mut VectorcraftApp| {
            sync_pen_use(app);
            told.borrow().clone()
        };
        assert_eq!(frame(&mut app), [false], "told at the first frame");
        assert_eq!(frame(&mut app), [false], "and not again while nothing changes");
        app.session.execute("brush.setCurrent", &json!({"name": "3 pt. Round"})).unwrap();
        assert_eq!(frame(&mut app), [false], "a brush without Stylus Wheel");
        let params = json!({"variation": [0, 0, 2], "modes": ["fixed", "fixed", "stylusWheel"]});
        app.session.execute("brush.options", &json!({"name": "3 pt. Round", "params": params})).unwrap();
        assert_eq!(frame(&mut app), [false, true], "its size on Stylus Wheel");
        app.select_tool("rectangle");
        assert_eq!(frame(&mut app), [false, true, false], "another tool");
        app.select_tool(ERASER);
        assert_eq!(frame(&mut app), [false, true, false], "the Eraser at its defaults");
        app.session.set_tool_option("sizeMode", &json!("stylusWheel"));
        app.session.set_tool_option("sizeVariation", &json!(4));
        assert_eq!(frame(&mut app), [false, true, false, true], "its size on Stylus Wheel");
    }

    #[test]
    fn the_host_is_told_when_the_tool_starts_and_stops_taking_the_pen() {
        use serde_json::json;
        let told = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let tell = told.clone();
        app.services.pen_use = Some(Box::new(move |used: PenUse| tell.borrow_mut().push(used.pen)));
        let frame = |app: &mut VectorcraftApp| {
            sync_pen_use(app);
            told.borrow().clone()
        };
        app.select_tool("paintbrush");
        assert_eq!(frame(&mut app), [false], "no document to draw in");
        app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        assert_eq!(frame(&mut app), [false, true], "the Paintbrush records the pen");
        assert_eq!(frame(&mut app), [false, true], "told once");

        // The Eraser at its defaults takes nothing from the pen, but the tip has to be seen coming back.
        let pen = PenSource::default();
        app.services.pen = Some(pen.clone());
        pen.set(reading(true));
        assert!(sync_eraser_tool(&mut app));
        assert_eq!(frame(&mut app), [false, true], "while the eraser end stands in for the Paintbrush");
        app.session.execute("file.close", &json!({})).unwrap();
        assert_eq!(frame(&mut app), [false, true, false], "no document is open");
        app.session.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        assert_eq!(frame(&mut app), [false, true, false, true], "it still stands in");
        app.select_tool(ERASER);
        assert_eq!(frame(&mut app), [false, true, false, true, false], "the Eraser chosen as a tool");
        app.session.set_tool_option("sizeMode", &json!("pressure"));
        app.session.set_tool_option("sizeVariation", &json!(4));
        assert_eq!(frame(&mut app), [false, true, false, true, false, true], "its size on Pressure");
    }
}
