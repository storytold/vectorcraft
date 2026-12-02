
#[test]
fn typed_ipps_fixture_preserves_queue_and_consent() {
    let target = std::env::var("PDFCRAFT_TYPED_IPPS_FIXTURE").expect("the private fixture provides its exact URI");
    let authority = target.strip_suffix("/ipp/pdfcraft").expect("the URI has the fixture's queue path");
    assert!(authority.starts_with("ipps://127.0.0.1:"));

    let mut app = PdfCraftApp::default();
    app.print_tasks.net.state.draft = net::Draft::for_address(&target);
    assert!(!send(&mut app));
    query(&mut app);
    assert!(matches!(&state(&app).draft.query, Query::Done(_)), "{:?}", state(&app).draft.query);
    assert!(!send(&mut app));

    app.print_tasks.net.state.draft.confirmed = true;
    app.print_tasks.net.state.draft.url = format!("{authority}/ipp/decoy");
    app.print_tasks.net.state.draft.address_edited();
    assert!(!state(&app).draft.confirmed);
    assert!(!send(&mut app));

    app.print_tasks.net.state.draft.url = target.clone();
    app.print_tasks.net.state.draft.address_edited();
    query(&mut app);
    assert!(matches!(&state(&app).draft.query, Query::Done(_)), "{:?}", state(&app).draft.query);
    app.print_tasks.net.state.draft.confirmed = true;
    assert!(send(&mut app));
    assert!(!state(&app).draft.confirmed);
    wait(&mut app, |a| !state(a).draft.running());
    assert!(
        matches!(&state(&app).draft.job, JobView::Finished(report) if report.outcome == Outcome::Completed),
        "{:?}",
        state(&app).draft.job
    );
    assert!(!send(&mut app));
}
