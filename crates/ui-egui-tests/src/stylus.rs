use craft::ui::runtime::pen::PenSource;

pub(crate) use vectorcraft_ui_egui::stylus::*;

mod tests {
    use super::*;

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
}
