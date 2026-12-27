use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) use vectorcraft_engine::file_access::*;

mod tests {
    use super::*;

    include!("../../engine/src/tests/support/file_access/tests.rs");

    #[test]
    fn a_read_only_fixture_is_removed_when_its_test_fails() {
        let (base, _) = folders("read-only-fixture");
        let file = base.join("out/locked.svg");
        std::fs::write(&file, "<svg/>").unwrap();
        let failed = std::panic::catch_unwind(|| {
            let _cleanup = ReadOnlyFixture { file: file.clone(), folder: base.clone() };
            let mut perms = std::fs::metadata(&file).unwrap().permissions();
            perms.set_readonly(true);
            std::fs::set_permissions(&file, perms).unwrap();
            assert!(std::fs::metadata(&file).unwrap().permissions().readonly(), "the fixture is read-only");
            panic!("a failed assertion");
        });
        let payload = failed.err().unwrap_or_else(|| panic!("the closure did not panic"));
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"a failed assertion"), "the test's own panic, not a setup failure");
        assert!(!base.exists(), "{} is left", base.display());
    }

    #[test]
    fn paths_inside_the_roots_pass_and_others_dont() {
        let (base, roots) = folders("inside");
        assert_eq!(roots.check(&s(base.join("in/a.svg")), Access::Read), Ok(()));
        assert_eq!(roots.check(&s(base.join("in")), Access::Read), Ok(()), "the root itself");
        assert_eq!(roots.check(&s(base.join("in/sub/new.svg")), Access::Read), Ok(()), "missing files are checked by their folder");
        assert_eq!(roots.check(&s(base.join("out/new/deeper/x.png")), Access::Write), Ok(()), "and by their nearest folder");
        let e = roots.check(&s(base.join("outside/secret.svg")), Access::Read).unwrap_err();
        assert!(e.starts_with("automation path rejected: outside the read root"), "{e}");
        // Read and write access are separate.
        let e = roots.check(&s(base.join("in/a.svg")), Access::Write).unwrap_err();
        assert!(e.contains("outside the write root"), "{e}");
        assert!(roots.check(&s(base.join("out/x.png")), Access::Read).unwrap_err().contains("outside the read root"));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_sibling_with_the_same_prefix_is_outside() {
        let (base, roots) = folders("prefix");
        std::fs::write(base.join("in2/b.svg"), "<svg/>").unwrap();
        assert!(roots.check(&s(base.join("in2/b.svg")), Access::Read).is_err(), "in2 is not inside in");
        assert!(roots.check(&format!("{}2/c.svg", s(base.join("in"))), Access::Read).is_err());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn parent_traversal_is_resolved_or_refused() {
        let (base, roots) = folders("dotdot");
        let sep = std::path::MAIN_SEPARATOR;
        let up = format!("{}{sep}..{sep}outside{sep}secret.svg", s(base.join("in")));
        assert!(roots.check(&up, Access::Read).unwrap_err().contains("outside the read root"), "`..` out of the root");
        let back = format!("{}{sep}..{sep}a.svg", s(base.join("in/sub")));
        assert_eq!(roots.check(&back, Access::Read), Ok(()), "`..` that stays inside");
        let missing = format!("{}{sep}nope{sep}..{sep}..{sep}outside{sep}x.svg", s(base.join("out")));
        let e = roots.check(&missing, Access::Write).unwrap_err();
        // Windows resolves `..` by name first (so does opening the file there): then it's outside.
        assert!(e.contains("parent traversal below a folder that doesn't exist") || e.contains("outside the write root"), "{e}");
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn relative_paths_resolve_against_the_working_directory() {
        let (base, roots) = folders("relative");
        // The tests' working directory is the crate's folder: not inside the roots.
        assert!(roots.check("a.svg", Access::Read).unwrap_err().contains("outside the read root"));
        assert!(roots.check("", Access::Read).unwrap_err().contains("path is empty"));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_missing_root_is_an_error_and_none_is_no_confinement() {
        let (base, _) = folders("missing");
        let e = AutomationRoots::new(&[&base.join("nope")], &[]).unwrap_err();
        assert!(e.starts_with("cannot open the automation read root"), "{e}");
        let e = AutomationRoots::new(&[], &[&base.join("in/a.svg")]).unwrap_err();
        assert!(
            e.starts_with("cannot open the automation write root")
                && e.ends_with(&std::io::Error::from(std::io::ErrorKind::NotADirectory).to_string()),
            "{e}"
        );
        assert!(AutomationRoots::new(&[Path::new("")], &[]).unwrap_err().starts_with("cannot open the automation read root ``"));
        assert!(AutomationRoots::new(&[], &[]).unwrap().is_none());
        // A missing folder among several is an error too.
        assert!(AutomationRoots::new(&[&base.join("in"), &base.join("nope")], &[]).unwrap_err().starts_with("cannot open the automation read root"));
        // One root alone grants only its own access.
        let read_only = AutomationRoots::new(&[&base.join("in")], &[]).unwrap().unwrap();
        let e = read_only.check(&s(base.join("in/x.svg")), Access::Write).unwrap_err();
        assert!(e.contains("write authority is absent"), "{e}");
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn no_roots_refuse_every_path() {
        let (base, roots) = folders("no-roots");
        let file = s(base.join("in/a.svg"));
        let none = AutomationRoots::none();
        assert_eq!(none.describe(), "read none; write none");
        confine(Some(&none), || {
            assert!(check_read(&file).unwrap_err().contains("read authority is absent"));
            assert!(check_write(&s(base.join("out/x.png"))).unwrap_err().contains("write authority is absent"));
            assert_eq!(unconfined(|| check_read(&file)), Ok(()), "the app's own folders");
        });
        // Inside roots in force, a path in them is refused too.
        confine(Some(&roots), || {
            assert_eq!(check_read(&file), Ok(()));
            assert!(confine(Some(&none), || check_read(&file)).is_err());
            assert_eq!(check_read(&file), Ok(()), "restored after the inner scope");
        });
        assert_eq!(check_read(&file), Ok(()));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn links_are_followed_before_comparing() {
        let (base, roots) = folders("links");
        #[cfg(unix)]
        let made = |target: &Path, link: &Path| std::os::unix::fs::symlink(target, link).is_ok();
        #[cfg(windows)]
        let made = |target: &Path, link: &Path| {
            let made =
                if target.is_dir() { std::os::windows::fs::symlink_dir(target, link) } else { std::os::windows::fs::symlink_file(target, link) };
            made.is_ok()
        };
        #[cfg(not(any(unix, windows)))]
        let made = |_: &Path, _: &Path| false;
        // Windows needs Developer Mode or elevation to make links: nothing to test without them.
        if !made(&base.join("outside/secret.svg"), &base.join("in/leak.svg")) {
            eprintln!("skipped: symbolic links can't be made here");
            let _ = std::fs::remove_dir_all(base);
            return;
        }
        assert!(roots.check(&s(base.join("in/leak.svg")), Access::Read).unwrap_err().contains("outside the read root"), "a file link out");
        assert!(made(&base.join("outside"), &base.join("out/away")));
        let e = roots.check(&s(base.join("out/away/new.png")), Access::Write).unwrap_err();
        assert!(e.contains("outside the write root"), "a folder link out: {e}");
        assert!(made(&base.join("outside/gone.svg"), &base.join("out/dangling.png")));
        let e = roots.check(&s(base.join("out/dangling.png")), Access::Write).unwrap_err();
        assert!(e.contains("a link that leads nowhere"), "writing would create the file outside: {e}");
        // A link to a folder inside the root stays inside.
        assert!(made(&base.join("in/sub"), &base.join("in/alias")));
        assert_eq!(roots.check(&s(base.join("in/alias/x.svg")), Access::Read), Ok(()));
        // A root given through a link is the folder it leads to.
        assert!(made(&base.join("in"), &base.join("in-link")));
        let linked = AutomationRoots::new(&[&base.join("in-link")], &[]).unwrap().unwrap();
        assert_eq!(linked.check(&s(base.join("in/a.svg")), Access::Read), Ok(()));
        let _ = std::fs::remove_dir_all(base);
    }

    /// #3546: several roots of a kind: a path inside any of them passes, one inside none is
    /// refused naming them all, and read and write stay separate.
    #[test]
    fn several_roots_of_a_kind_each_grant_their_access() {
        let (base, _) = folders("several");
        std::fs::create_dir_all(base.join("out2")).unwrap();
        std::fs::write(base.join("in2/b.svg"), "<svg/>").unwrap();
        let roots = AutomationRoots::new(&[&base.join("in"), &base.join("in2")], &[&base.join("out"), &base.join("out2")]).unwrap().unwrap();
        assert_eq!(roots.check(&s(base.join("in/a.svg")), Access::Read), Ok(()));
        assert_eq!(roots.check(&s(base.join("in2/b.svg")), Access::Read), Ok(()));
        let e = roots.check(&s(base.join("outside/secret.svg")), Access::Read).unwrap_err();
        assert!(e.starts_with("automation path rejected: outside the read roots ") && e.contains(", "), "{e}");
        assert_eq!(roots.check(&s(base.join("out/x.png")), Access::Write), Ok(()));
        assert_eq!(roots.check(&s(base.join("out2/new/x.png")), Access::Write), Ok(()));
        assert!(roots.check(&s(base.join("outside/x.png")), Access::Write).unwrap_err().contains("outside the write roots"));
        // Read and write access stay separate with several roots.
        assert!(roots.check(&s(base.join("in2/b.svg")), Access::Write).is_err());
        assert!(roots.check(&s(base.join("out2/x.png")), Access::Read).is_err());
        // `..` out of one root into another root's sibling is still outside.
        let sep = std::path::MAIN_SEPARATOR;
        let up = format!("{}{sep}..{sep}outside{sep}secret.svg", s(base.join("in2")));
        assert!(roots.check(&up, Access::Read).is_err());
        // A folder given twice (here once through `..`) counts once.
        let twice = AutomationRoots::new(&[&base.join("in"), &base.join("in/sub/..")], &[]).unwrap().unwrap();
        assert!(!twice.describe().contains(", "), "{}", twice.describe());
        assert!(twice.describe().ends_with("; write none"), "{}", twice.describe());
        let _ = std::fs::remove_dir_all(base);
    }

    /// A link inside one root that leads into another root of the same kind stays inside; one that
    /// leads out of all of them is outside.
    #[cfg(unix)]
    #[test]
    fn links_between_several_roots() {
        let (base, _) = folders("several-links");
        std::fs::write(base.join("in2/b.svg"), "<svg/>").unwrap();
        std::os::unix::fs::symlink(base.join("in2/b.svg"), base.join("in/to-in2.svg")).unwrap();
        std::os::unix::fs::symlink(base.join("outside/secret.svg"), base.join("in2/leak.svg")).unwrap();
        let roots = AutomationRoots::new(&[&base.join("in"), &base.join("in2")], &[]).unwrap().unwrap();
        assert_eq!(roots.check(&s(base.join("in/to-in2.svg")), Access::Read), Ok(()));
        assert!(roots.check(&s(base.join("in2/leak.svg")), Access::Read).unwrap_err().contains("outside the read roots"));
        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(windows)]
    // test-lint: allow never-run Windows only; CI runs tests on Linux and FreeBSD
    #[test]
    fn windows_ignores_case_and_refuses_devices() {
        let (base, roots) = folders("case");
        let upper = s(base.join("IN/A.SVG"));
        assert_eq!(roots.check(&upper, Access::Read), Ok(()), "{upper}");
        assert_eq!(roots.check(&s(base.join("In/Sub/New.svg")), Access::Read), Ok(()));
        let e = roots.check(&s(base.join("out/NUL")), Access::Write).unwrap_err();
        assert!(e.contains("reserved device names"), "{e}");
        assert!(roots.check(&s(base.join("out/com1.txt")), Access::Write).is_err());
        let e = roots.check(&s(base.join("out/COM¹.txt")), Access::Write).unwrap_err();
        assert!(e.contains("reserved device names"), "{e}");
        assert_eq!(roots.check(&s(base.join("out/console.txt")), Access::Write), Ok(()));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn scopes_nest_and_carry_to_other_threads() {
        let (base, roots) = folders("scopes");
        let outside = s(base.join("outside/secret.svg"));
        assert_eq!(check_read(&outside), Ok(()), "nothing is confined by default");
        confine(Some(&roots), || {
            assert!(check_read(&outside).is_err());
            assert_eq!(unconfined(|| check_read(&outside)), Ok(()));
            assert!(check_read(&outside).is_err(), "restored after unconfined");
            let handle = ScopeHandle::capture();
            let o = outside.clone();
            let there = std::thread::spawn(move || (check_read(&o).is_ok(), handle.run(|| check_read(&o).is_ok()))).join().unwrap();
            assert_eq!(there, (true, false), "another thread is confined only in the captured scope");
        });
        assert_eq!(check_read(&outside), Ok(()), "restored after confine");
        let r = std::panic::catch_unwind(|| confine(Some(&roots), || panic!("boom")));
        assert!(r.is_err());
        assert_eq!(check_read(&outside), Ok(()), "restored after a panic");
        assert_eq!(confine(None, || check_read(&outside)), Ok(()));
        let _ = std::fs::remove_dir_all(base);
    }

    /// Work moved to a thread with a deep stack reads only the files its caller may read, under the
    /// caller's number for them.
    #[test]
    fn a_deep_stack_thread_reads_in_the_callers_scope() {
        use vectorcraft_doc::placed_document::read_access;
        use vectorcraft_engine_base::file_access::{LinkedFiles, ScriptGate, ScriptScope, with_script_gate};
        // A session registers how the scope is carried.
        let _session = crate::Session::new();
        let (base, roots) = folders("deep-stack");
        let (inside, outside) = (s(base.join("in/a.svg")), s(base.join("outside/secret.svg")));
        let there = || vectorcraft_doc::depth::with_deep_stack(|| (check_read(&inside).is_ok(), check_read(&outside).is_ok(), read_access()));
        confine(Some(&roots), || {
            assert_eq!(there(), (true, false, read_access()));
            unconfined(|| assert_eq!(there(), (true, true, read_access())));
        });
        let gate = ScriptGate {
            read: ScriptScope::of_folder(&base.join("in")),
            write: ScriptScope::default(),
            documents: vec![],
            held: vec![],
            linked: LinkedFiles::default(),
            also: None,
        };
        with_script_gate(gate, || assert_eq!(there(), (true, false, read_access()), "a script's command"));
        assert_eq!(there(), (true, true, read_access()));
        let _ = std::fs::remove_dir_all(base);
    }

    /// Work captured with [`ScopeHandle::capture_now`] before the process is confined stays
    /// unconfined when it runs after; work captured with [`ScopeHandle::capture`] is confined then.
    #[test]
    fn a_scope_captured_now_stays_unconfined_after_the_process_is_confined() {
        if !crate::tests::in_own_process("file_access::tests::a_scope_captured_now_stays_unconfined_after_the_process_is_confined") {
            return;
        }
        let (base, roots) = folders("captured-process");
        let outside = s(base.join("outside/secret.svg"));
        let (now, plain) = std::thread::spawn(|| (ScopeHandle::capture_now(), ScopeHandle::capture())).join().unwrap();
        assert!(confine_process(roots));
        assert_eq!(now.run(|| check_read(&outside)), Ok(()), "captured now, before the process was confined");
        assert!(plain.run(|| check_read(&outside)).is_err(), "captured plainly, run after the process was confined");
        let later = std::thread::spawn(ScopeHandle::capture_now).join().unwrap();
        assert!(later.run(|| check_read(&outside)).is_err(), "captured now, after the process was confined");
        let _ = std::fs::remove_dir_all(base);
    }

    #[cfg(windows)]
    // test-lint: allow never-run Windows only; CI runs tests on Linux and FreeBSD
    #[test]
    fn windows_refuses_a_stream_inside_a_write_root() {
        let (base, roots) = folders("streams");
        let e = roots.check(&s(base.join("out").join("x.svg:evil")), Access::Write).unwrap_err();
        assert!(e.contains("alternate data streams"), "{e}");
        assert_eq!(roots.check(&s(base.join("out/x.svg")), Access::Write), Ok(()));
        let _ = std::fs::remove_dir_all(base);
    }
}
