//! Hand-written "raw OS data" <-> "expected stored data" pairs.
//!
//! Per the brief: the answer key never computes normalisation, redaction or exclusion. Every
//! piece of content a persona script uses carries both the raw value a watcher would report and
//! the value EVENTS.md says the core must store for it, written out by hand. The generator emits
//! the raw value in [`kudu_capture::Signal`]s; [`crate::key`] uses the expected value directly.

/// A stable app identity: the raw id a watcher would report, and the id EVENTS.md says the core
/// stores for it (ASCII-lowercased, trimmed).
#[derive(Clone, Debug)]
pub(crate) struct App {
    pub raw_id: &'static str,
    pub raw_name: &'static str,
    pub expected_id: &'static str,
    /// True for apps on the default excluded-app list (password managers, keychains): the
    /// `app` bucket's own observation becomes `Excluded` for these, independently of whatever
    /// the `window` bucket does. See EVENTS.md "Exclusions".
    pub is_excluded_app: bool,
    /// True for browsers on the default list: their windows fail closed, so the core stores
    /// an empty title for them (EVENTS.md "Browsers fail closed").
    pub is_browser: bool,
}

impl App {
    pub(crate) const fn new(
        raw_id: &'static str,
        raw_name: &'static str,
        expected_id: &'static str,
    ) -> App {
        App {
            raw_id,
            raw_name,
            expected_id,
            is_excluded_app: false,
            is_browser: false,
        }
    }

    pub(crate) const fn browser(
        raw_id: &'static str,
        raw_name: &'static str,
        expected_id: &'static str,
    ) -> App {
        App {
            raw_id,
            raw_name,
            expected_id,
            is_excluded_app: false,
            is_browser: true,
        }
    }

    pub(crate) const fn excluded(
        raw_id: &'static str,
        raw_name: &'static str,
        expected_id: &'static str,
    ) -> App {
        App {
            raw_id,
            raw_name,
            expected_id,
            is_excluded_app: true,
            is_browser: false,
        }
    }
}

/// What a window/browser observation is expected to become once privacy rules apply.
#[derive(Clone, Debug)]
pub(crate) enum Expect {
    Excluded,
    Normal {
        doc: Option<String>,
        domain: Option<String>,
    },
}

impl Expect {
    pub(crate) fn none() -> Expect {
        Expect::Normal {
            doc: None,
            domain: None,
        }
    }

    pub(crate) fn doc(doc: impl Into<String>) -> Expect {
        Expect::Normal {
            doc: Some(doc.into()),
            domain: None,
        }
    }

    pub(crate) fn url(doc: impl Into<String>, domain: impl Into<String>) -> Expect {
        Expect::Normal {
            doc: Some(doc.into()),
            domain: Some(domain.into()),
        }
    }
}

/// What a stretch of this content truly was (I5): its context (`None`: no context) and its
/// activity type. Written by hand per persona, never computed: the eval's answer key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Truth {
    pub context: Option<&'static str>,
    pub activity: &'static str,
}

/// A focused window, as a watcher would report it (raw), plus its expected stored shape.
#[derive(Clone, Debug)]
pub(crate) struct WindowContent {
    pub app: App,
    pub raw_title: String,
    pub raw_path: Option<String>,
    pub raw_url: Option<String>,
    pub edited: bool,
    pub untitled: bool,
    pub private: bool,
    pub expect: Expect,
    /// The title the core stores, written by hand when redaction changes the raw one.
    pub stored_title: Option<String>,
    /// What this content truly is (for a browser window, what its tab is).
    pub truth: Option<Truth>,
}

impl WindowContent {
    pub(crate) fn new(app: &App, raw_title: impl Into<String>, expect: Expect) -> Self {
        WindowContent {
            app: app.clone(),
            raw_title: raw_title.into(),
            raw_path: None,
            raw_url: None,
            edited: false,
            untitled: false,
            private: false,
            expect,
            stored_title: None,
            truth: None,
        }
    }

    /// The stored title, when redaction changes the raw one.
    pub(crate) fn stored_title(mut self, title: impl Into<String>) -> Self {
        self.stored_title = Some(title.into());
        self
    }

    /// What this content truly is: a context (`None`: no context) and an activity type.
    pub(crate) fn truth(mut self, context: Option<&'static str>, activity: &'static str) -> Self {
        self.truth = Some(Truth { context, activity });
        self
    }

    /// The title the core stores (METRICS.md §2's window fallback reads it): empty for a
    /// browser's window, else the hand-written stored title, else the raw one.
    pub(crate) fn expected_title(&self) -> String {
        if self.app.is_browser {
            String::new()
        } else {
            self.stored_title
                .clone()
                .unwrap_or_else(|| self.raw_title.clone())
        }
    }

    pub(crate) fn with_path(mut self, raw_path: impl Into<String>) -> Self {
        self.raw_path = Some(raw_path.into());
        self
    }

    pub(crate) fn with_url(mut self, raw_url: impl Into<String>) -> Self {
        self.raw_url = Some(raw_url.into());
        self
    }

    pub(crate) fn edited_if(mut self, edited: bool) -> Self {
        self.edited = edited;
        self
    }

    pub(crate) fn private(mut self) -> Self {
        self.private = true;
        self
    }
}

/// A browser's active tab, as its extension would report it (raw), plus its expected stored
/// shape. `browser` is the browser the tab lives in; its `expected_id` is used verbatim as the
/// browser bucket's stable `BucketRef.app` (the extension knows its own identity; it needs no
/// redaction).
#[derive(Clone, Debug)]
pub(crate) struct BrowserContent {
    pub browser: App,
    pub raw_url: String,
    pub raw_title: String,
    pub private: bool,
    pub expect: Expect,
    /// The title the core stores, written by hand when redaction changes the raw one.
    pub stored_title: Option<String>,
}

impl BrowserContent {
    pub(crate) fn new(
        browser: &App,
        raw_url: impl Into<String>,
        raw_title: impl Into<String>,
        expect: Expect,
    ) -> Self {
        BrowserContent {
            browser: browser.clone(),
            raw_url: raw_url.into(),
            raw_title: raw_title.into(),
            private: false,
            expect,
            stored_title: None,
        }
    }

    pub(crate) fn private(mut self) -> Self {
        self.private = true;
        self
    }

    /// The stored title, when redaction changes the raw one.
    pub(crate) fn stored_title(mut self, title: impl Into<String>) -> Self {
        self.stored_title = Some(title.into());
        self
    }

    /// The title the core stores: the hand-written one, else the raw one.
    pub(crate) fn expected_title(&self) -> String {
        self.stored_title
            .clone()
            .unwrap_or_else(|| self.raw_title.clone())
    }
}
