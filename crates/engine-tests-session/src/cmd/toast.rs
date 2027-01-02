use serde_json::{Value, json};
use vectorcraft_engine::Session;

pub(crate) use vectorcraft_engine::cmd::toast::*;

mod tests {
    use super::*;

    #[test]
    fn a_message_queued_by_the_app_shows_for_0_5_to_60_seconds() {
        let mut s = Session::new();
        for seconds in [f64::INFINITY, 1e9, f64::NEG_INFINITY, 0.0, f64::NAN, 10.0] {
            s.toast(Toast { seconds, ..Toast::new("m", Level::Info) });
        }
        let got: Vec<f64> = s.take_toasts().iter().map(|t| t.seconds).collect();
        assert_eq!(got, vec![MAX_SECONDS, MAX_SECONDS, MIN_SECONDS, MIN_SECONDS, DEFAULT_SECONDS, 10.0]);
    }

    #[test]
    fn the_oldest_waiting_message_goes_past_the_limit() {
        let mut s = Session::new();
        for i in 0..MAX_QUEUED + 2 {
            s.toast(Toast::new(format!("{i}"), Level::Info));
        }
        let left: Vec<String> = s.take_toasts().into_iter().map(|t| t.message).collect();
        assert_eq!(left.len(), MAX_QUEUED);
        assert_eq!(left.first().map(String::as_str), Some("2"));
        assert_eq!(left.last().map(String::as_str), Some("33"));
    }

    #[test]
    fn a_script_raises_a_message_with_vc_run() {
        let mut s = Session::new();
        let r = s
            .execute(
                "script.run",
                &json!({"source": "vc.run('app.toast', {message: 'Done: ' + (1 + 1), level: 'success'});", "name": "t.js", "answers": []}),
            )
            .unwrap();
        assert!(r.get("error").is_none_or(Value::is_null), "{r}");
        assert_eq!(s.take_toasts(), vec![Toast::new("Done: 2", Level::Success)]);
    }

    #[test]
    fn a_failed_script_run_puts_the_documents_back_and_keeps_its_messages() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let art = format!("{:?}", s.active().unwrap().doc.layers);
        let e = s
            .execute(
                "script.run",
                &json!({
                    "source": "vc.run('shape.rectangle', {x: 0, y: 0, width: 10, height: 10}); vc.run('app.toast', {message: 'Failed: no artboard'}); throw new Error('stop');",
                    "name": "t.js",
                    "answers": [],
                }),
            )
            .unwrap_err()
            .to_string();
        assert!(e.contains("stop"), "{e}");
        assert_eq!(format!("{:?}", s.active().unwrap().doc.layers), art, "the rectangle is put back");
        assert_eq!(s.take_toasts(), vec![Toast::new("Failed: no artboard", Level::Info)]);
    }

    #[test]
    fn a_command_batch_raises_its_messages_in_order() {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        s.execute(
            "command.batch",
            &json!({"commands": [
                {"command": "app.toast", "params": {"message": "one"}},
                {"command": "app.toast", "params": {"message": "two", "level": "warning"}},
            ]}),
        )
        .unwrap();
        assert_eq!(s.take_toasts(), vec![Toast::new("one", Level::Info), Toast::new("two", Level::Warning)]);
    }
}
