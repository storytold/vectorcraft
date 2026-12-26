fn input_request(app: &mut VectorcraftApp, method: &str, params: Value) -> Value {
    let (req, _) = ControlRequest::new(method, params);
    let Reply::Done(r) = handle(app, &crate::testing::ui_context(), &req) else { panic!("expected immediate reply") };
    r
}
