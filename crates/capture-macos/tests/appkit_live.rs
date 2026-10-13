//! The real watcher against real AppKit document windows, in one process, with no
//! Accessibility grant needed: a process may always read its own windows.
//!
//! The test process opens NSDocument windows and makes itself frontmost; the macOS watcher
//! (real NSWorkspace notifications, real AX reads and observers, real timer) reports them; its
//! signals go through the real recorder into an encrypted store; and the store's decrypted
//! pages, WAL and raw bytes are scanned for planted strings. It walks a document through the
//! states TextEdit's would go through (untitled, edited, saved, edited, closed), then an
//! excluded app, a browser (never read), a lock and a sleep.
//!
//! It shows windows and takes the focus, so it is ignored by default:
//!
//!     cargo test -p solo-capture-macos --test appkit_live -- --ignored

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if !args
        .iter()
        .any(|a| a == "--ignored" || a == "--include-ignored")
    {
        println!("\nrunning 1 test\ntest appkit_live ... ignored, shows windows and takes the focus\n\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out\n");
        return;
    }
    println!("\nrunning 1 test");
    live::run();
    println!("test appkit_live ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n");
}

#[cfg(target_os = "macos")]
mod live {
    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSDocument,
        NSDocumentChangeType, NSEventMask, NSRunningApplication, NSWindow, NSWindowController,
        NSWindowStyleMask,
    };
    use objc2_foundation::{
        NSDate, NSDefaultRunLoopMode, NSDistributedNotificationCenter, NSPoint, NSRect, NSSize,
        NSString, NSURL,
    };
    use solo_capture::{BucketKind, CollectSink, Sink, Watcher};
    use solo_capture_macos::core::Config;
    use solo_capture_macos::macos::{self, strings, sys, MacEvent, MacOptions, MacWatcher};
    use solo_core::key::Key;
    use solo_core::metrics::{self, MetricsConfig};
    use solo_core::model::EventData;
    use solo_core::recorder::Recorder;
    use solo_core::store::Store;
    use solo_core::time::FixedOffset;
    use solo_core::Ms;
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::Arc;

    const HOST: &str = "appkit-live";
    const NORMAL: u8 = 0;
    const EXCLUDED: u8 = 1;
    const BROWSER: u8 = 2;

    const PLANTED: &[&str] = &[
        "jane.doe.7731@example.com",
        "4111 1111 1111 1111",
        "PLANTED-EXCLUDED",
        "PLANTED-BROWSER",
        "PLANTED-LOCKED",
    ];

    /// Runs AppKit's event loop for `secs`, as `NSApp.run` would: events are dispatched (so
    /// key and main windows update like a real app's), and the run loop's timers and sources
    /// (the watcher's tick, AX observers, notifications) fire meanwhile.
    fn spin(app: &NSApplication, secs: f64) {
        let until = NSDate::dateWithTimeIntervalSinceNow(secs);
        loop {
            // One autorelease pool per event, as NSApp.run has: without it nothing autoreleased
            // is ever freed, and a closed window would stay alive (and focused, to AX).
            let more = objc2::rc::autoreleasepool(|_| {
                let ev = app.nextEventMatchingMask_untilDate_inMode_dequeue(
                    NSEventMask::Any,
                    Some(&until),
                    unsafe { NSDefaultRunLoopMode },
                    true,
                );
                match ev {
                    Some(e) => {
                        app.sendEvent(&e);
                        true
                    }
                    None => false,
                }
            });
            if !more || until.timeIntervalSinceNow() <= 0.0 {
                break;
            }
        }
    }

    fn now_ms() -> Ms {
        sys::now().wall_ms
    }

    struct Harness {
        mtm: MainThreadMarker,
        app: Retained<NSApplication>,
        rec: Recorder,
        sink: Arc<CollectSink>,
        own: String,
        status: Arc<std::sync::Mutex<solo_capture_macos::core::WatcherStatus>>,
        placeholders: std::cell::RefCell<Vec<Retained<NSWindow>>>,
    }

    impl Harness {
        /// Runs the main run loop for `secs`, then feeds everything the watcher sent into the
        /// recorder and flushes.
        fn step(&mut self, secs: f64) {
            spin(&self.app, secs);
            for s in self.sink.take() {
                self.rec.signal(&s).unwrap();
            }
            self.rec.flush().unwrap();
        }

        fn front(&self) {
            #[allow(deprecated)]
            self.app.activateIgnoringOtherApps(true);
        }

        /// The data of the latest window event for this process.
        fn last_window(&self) -> EventData {
            let events = self.rec.store().events(HOST, 0, i64::MAX / 2).unwrap();
            let windows = self.rec.store().buckets(Some(HOST)).unwrap();
            let window_bucket = windows
                .iter()
                .find(|b| b.kind == BucketKind::Window)
                .expect("a window bucket")
                .id;
            events
                .into_iter()
                .filter(|e| e.bucket_id == window_bucket)
                .max_by_key(|e| (e.event.end, e.id))
                .map(|e| e.event.data)
                .expect("a window event")
        }

        fn new_doc(&self) -> (Retained<NSDocument>, Retained<NSWindowController>) {
            let doc = NSDocument::initWithType_error(
                NSDocument::alloc(self.mtm),
                &NSString::from_str("public.plain-text"),
            )
            .unwrap();
            let window = unsafe {
                NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(self.mtm),
                    NSRect::new(NSPoint::new(200.0, 200.0), NSSize::new(480.0, 240.0)),
                    NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
                    NSBackingStoreType::Buffered,
                    false,
                )
            };
            unsafe { window.setReleasedWhenClosed(false) };
            let wc = NSWindowController::initWithWindow(
                NSWindowController::alloc(self.mtm),
                Some(&window),
            );
            doc.addWindowController(&wc);
            doc.showWindows();
            if let Some(w) = wc.window() {
                w.makeKeyAndOrderFront(None);
            }
            self.front();
            (doc, wc)
        }

        /// Closes without saving. In this test process (no `NSApp.run`), AppKit keeps the closed
        /// window as `NSApp.keyWindow`, alive and answering AX, which an app with its own event
        /// loop doesn't do; so the fixture then focuses an empty, untitled-less window. That reads
        /// exactly like an app with no window (an empty title and no document), which is what
        /// the watcher stores in both cases.
        fn close(&self, doc: Retained<NSDocument>, wc: Retained<NSWindowController>) {
            objc2::rc::autoreleasepool(|_| {
                if let Some(w) = wc.window() {
                    w.orderOut(None);
                    w.close();
                }
                doc.close();
                wc.setWindow(None);
            });
            let empty = unsafe {
                NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(self.mtm),
                    NSRect::new(NSPoint::new(10.0, 10.0), NSSize::new(80.0, 40.0)),
                    NSWindowStyleMask::Titled,
                    NSBackingStoreType::Buffered,
                    false,
                )
            };
            unsafe { empty.setReleasedWhenClosed(false) };
            empty.setTitle(&NSString::from_str(""));
            empty.makeKeyAndOrderFront(None);
            self.front();
            self.placeholders.borrow_mut().push(empty);
        }

        fn reads(&self) -> u64 {
            self.status.lock().unwrap().window_reads
        }

        /// Steps until the latest window event satisfies `ok`, keeping this process in front,
        /// for up to `secs`. Fails with what was frontmost, which is the usual culprit.
        fn until(&mut self, what: &str, secs: f64, ok: impl Fn(&EventData) -> bool) -> EventData {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs_f64(secs);
            loop {
                self.front();
                self.step(0.5);
                let w = self.last_window();
                if ok(&w) {
                    return w;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "{what}: the last window event is {w:?}; frontmost {:?}",
                    sys::frontmost()
                );
            }
        }
    }

    fn window_fields(d: &EventData) -> (String, Option<String>, bool, bool) {
        match d {
            EventData::Window {
                title,
                doc,
                edited,
                untitled,
                ..
            } => (title.clone(), doc.clone(), *edited, *untitled),
            other => panic!("expected a window event, got {other:?}"),
        }
    }

    fn post(name: &str) {
        unsafe {
            NSDistributedNotificationCenter::defaultCenter()
                .postNotificationName_object_userInfo_deliverImmediately(
                    &NSString::from_str(name),
                    None,
                    None,
                    true,
                );
        }
    }

    pub fn run() {
        let mtm = MainThreadMarker::new().expect("the test runs on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();
        let own = sys::app_info(&NSRunningApplication::currentApplication()).app_id;
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("live.db");
        let key = Key::generate().unwrap();
        let rec = Recorder::new(Store::open_with_key(&db, &key).unwrap()).unwrap();

        let mode = Arc::new(AtomicU8::new(NORMAL));
        let skip = {
            let mode = mode.clone();
            let own = own.clone();
            Arc::new(move |app: &str| {
                solo_core::privacy::is_browser(app)
                    || (app == own && mode.load(Ordering::SeqCst) != NORMAL)
            })
        };
        let strings = strings::doc_strings();
        let untitled_name = strings.untitled[0].clone();
        let mut cfg = Config::new(HOST, skip, strings);
        cfg.window_poll_ticks = 2;
        let mut watcher = MacWatcher::new(
            cfg,
            MacOptions {
                test_notifications: true,
                self_test: true,
                tick_s: 0.25,
                tolerance_s: 0.05,
            },
        );
        let sink = CollectSink::new();
        let mut h = Harness {
            mtm,
            app,
            rec,
            sink: sink.clone(),
            own: own.clone(),
            status: watcher.status_handle(),
            placeholders: Default::default(),
        };
        h.front();
        spin(&h.app, 0.5);
        watcher.start(sink.clone() as Arc<dyn Sink>).unwrap();

        // 1. A new document: untitled, not edited.
        let (doc, wc) = h.new_doc();
        let w = h.until("a new document", 6.0, |w| {
            matches!(w, EventData::Window { untitled: true, .. })
        });
        let (title, path, edited, untitled) = window_fields(&w);
        assert_eq!(
            title, untitled_name,
            "AppKit's own untitled name, in the system's language"
        );
        assert!(
            untitled && !edited && path.is_none(),
            "new document: {title} {path:?} edited {edited} untitled {untitled}"
        );

        // 2. Typing: edited (the close button's AXEdited), still untitled.
        doc.updateChangeCount(NSDocumentChangeType::ChangeDone);
        let w = h.until("after typing", 6.0, |w| {
            matches!(w, EventData::Window { edited: true, .. })
        });
        let (_, path, edited, untitled) = window_fields(&w);
        assert!(edited && untitled && path.is_none(), "after typing");

        // 3. Saved to a path whose name holds an email and a card number: the path lands,
        //    redacted, and the document is no longer edited or untitled.
        let file = dir
            .path()
            .join("report jane.doe.7731@example.com 4111 1111 1111 1111.txt");
        std::fs::write(&file, "planted").unwrap();
        let url = NSURL::fileURLWithPath(&NSString::from_str(file.to_str().unwrap()));
        doc.setFileURL(Some(&url));
        doc.updateChangeCount(NSDocumentChangeType::ChangeCleared);
        let w = h.until("after saving", 6.0, |w| {
            matches!(
                w,
                EventData::Window {
                    doc: Some(_),
                    edited: false,
                    ..
                }
            )
        });
        let (title, path, edited, untitled) = window_fields(&w);
        let expected = dir.path().join("report [email] [number].txt");
        assert_eq!(
            path.as_deref(),
            expected.to_str(),
            "saved: the path, redacted"
        );
        assert_eq!(title, "report [email] [number].txt");
        assert!(!edited && !untitled, "saved: neither edited nor untitled");

        // 4. Typing again: edited, with its path.
        doc.updateChangeCount(NSDocumentChangeType::ChangeDone);
        let w = h.until("typing after saving", 6.0, |w| {
            matches!(
                w,
                EventData::Window {
                    doc: Some(_),
                    edited: true,
                    ..
                }
            )
        });
        let (_, path, edited, _) = window_fields(&w);
        assert!(edited && path.is_some(), "typing after saving");

        // 5. Closed without saving: no window any more.
        h.close(doc, wc);
        let w = h.until(
            "after closing",
            6.0,
            |w| matches!(w, EventData::Window { doc: None, title, .. } if title.is_empty()),
        );
        let (title, path, _, _) = window_fields(&w);
        assert!(
            title.is_empty() && path.is_none(),
            "after closing: {title:?} {path:?}"
        );

        // 6. An excluded app with a planted title: never read, nothing kept, time excluded.
        let reads = h.reads();
        h.rec
            .set_user_exclusions(std::slice::from_ref(&h.own), &[], now_ms())
            .unwrap();
        mode.store(EXCLUDED, Ordering::SeqCst);
        let excluded_from = now_ms();
        let (doc2, wc2) = h.new_doc();
        let f2 = dir.path().join("PLANTED-EXCLUDED-title.txt");
        std::fs::write(&f2, "x").unwrap();
        doc2.setFileURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(
            f2.to_str().unwrap(),
        ))));
        h.step(2.0);
        let excluded_to = now_ms();
        assert_eq!(h.reads(), reads, "an excluded app's window is never read");
        assert_eq!(h.last_window(), EventData::Excluded);
        h.close(doc2, wc2);

        // 7. A browser (here: this process, treated as one): its window is never read.
        h.rec.set_user_exclusions(&[], &[], now_ms()).unwrap();
        mode.store(BROWSER, Ordering::SeqCst);
        let (doc3, wc3) = h.new_doc();
        let f3 = dir.path().join("PLANTED-BROWSER-title.txt");
        std::fs::write(&f3, "x").unwrap();
        doc3.setFileURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(
            f3.to_str().unwrap(),
        ))));
        h.step(2.0);
        assert_eq!(h.reads(), reads, "a browser's window is never read");
        let (title, path, _, _) = window_fields(&h.last_window());
        assert!(title.is_empty() && path.is_none());
        mode.store(NORMAL, Ordering::SeqCst);

        // 8. Locked (the test notification, observed by the same handler as the system's):
        //    nothing is recorded, then recording resumes.
        post(macos::TEST_SCREEN_LOCKED);
        h.step(0.75);
        let locked_from = now_ms();
        let f4 = dir.path().join("PLANTED-LOCKED-title.txt");
        std::fs::write(&f4, "x").unwrap();
        doc3.setFileURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(
            f4.to_str().unwrap(),
        ))));
        h.step(2.0);
        let locked_to = now_ms();
        assert!(h.status.lock().unwrap().locked, "the watcher saw the lock");
        doc3.setFileURL(Some(&url));
        post(macos::TEST_SCREEN_UNLOCKED);
        h.step(1.5);
        let (_, path, _, _) = window_fields(&h.last_window());
        assert_eq!(
            path.as_deref(),
            expected.to_str(),
            "recording resumed after the unlock"
        );

        // 9. Asleep, through the watcher's own handlers with injected events.
        macos::post(MacEvent::WillSleep);
        h.step(1.0);
        assert!(h.status.lock().unwrap().asleep);
        macos::post(MacEvent::DidWake);
        h.step(1.0);
        assert!(!h.status.lock().unwrap().asleep);
        h.close(doc3, wc3);
        h.step(0.5);

        watcher.stop().unwrap();
        for w in h.placeholders.borrow().iter() {
            w.orderOut(None);
        }
        let end = now_ms();
        let m = metrics::compute(
            h.rec.store(),
            HOST,
            0,
            end + 1,
            &MetricsConfig::default(),
            &FixedOffset::UTC,
        )
        .unwrap();
        // Nobody touches the Mac during an unattended run, so the metrics call all of it idle
        // (idle outranks excluded); the excluded time is checked on the stored app events.
        let store = h.rec.store();
        let app_bucket = store
            .buckets(Some(HOST))
            .unwrap()
            .into_iter()
            .find(|b| b.kind == BucketKind::App)
            .unwrap()
            .id;
        let excluded_ms: Ms = store
            .events(HOST, 0, end + 1)
            .unwrap()
            .into_iter()
            .filter(|e| e.bucket_id == app_bucket && e.event.data == EventData::Excluded)
            .map(|e| e.event.duration())
            .sum();
        assert!(
            excluded_ms >= (excluded_to - excluded_from) / 2,
            "excluded time recorded: {excluded_ms} ms of {} ms",
            excluded_to - excluded_from
        );
        assert!(
            m.locked_ms >= (locked_to - locked_from) / 2,
            "locked: {}",
            m.locked_ms
        );
        assert!(m.asleep_ms > 0, "asleep: {}", m.asleep_ms);
        let decrypted_live = [
            solo_testkit::decrypted_db(&db, &key),
            solo_testkit::decrypted_wal(&db, &key),
        ]
        .concat();
        store.checkpoint().unwrap();
        for (name, bytes) in [("decrypted before checkpoint", decrypted_live.clone())]
            .into_iter()
            .chain(solo_testkit::every_byte(&db, &key))
        {
            for p in PLANTED {
                assert!(
                    !solo_testkit::contains(&bytes, p),
                    "planted {p:?} found in {name}"
                );
            }
        }
        assert!(
            solo_testkit::contains(&decrypted_live, "report [email] [number].txt"),
            "the redacted name is stored, and the scan can see it"
        );
        println!(
            "appkit_live: {} window reads, excluded {} ms, locked {} ms, asleep {} ms, AX notifications {}",
            h.reads(),
            excluded_ms,
            m.locked_ms,
            m.asleep_ms,
            macos::ax_notifications()
        );
    }
}
