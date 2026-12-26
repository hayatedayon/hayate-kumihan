use std::cell::Cell;
use std::sync::{Mutex, PoisonError};
thread_local! {
    static SITE: Cell<Option<&'static str>> = const { Cell::new(None) };
    static ONCE: Cell<bool> = const { Cell::new(false) };
}
pub(crate) fn arm(site: &'static str) {
    SITE.with(|c| c.set(Some(site)));
    ONCE.with(|c| c.set(false));
}
/// Like [`arm`], but only the first call to `check(site)` panics.
pub(crate) fn arm_once(site: &'static str) {
    SITE.with(|c| c.set(Some(site)));
    ONCE.with(|c| c.set(true));
}
pub(crate) fn disarm() {
    SITE.with(|c| c.set(None));
    ONCE.with(|c| c.set(false));
}
type Hook = (&'static str, Box<dyn FnOnce()>);
thread_local! {
    static HOOK: std::cell::RefCell<Option<Hook>> =
        const { std::cell::RefCell::new(None) };
}
/// Runs `action` once, on this thread, the next time `check(site)` is reached.
pub(crate) fn hook(site: &'static str, action: impl FnOnce() + 'static) {
    HOOK.with(|h| *h.borrow_mut() = Some((site, Box::new(action))));
}
/// Panics when `site` is the armed one.
pub(crate) fn check(site: &'static str) {
    let action = HOOK.with(|h| {
        let mut slot = h.borrow_mut();
        match slot.as_ref() {
            Some((armed, _)) if *armed == site => slot.take().map(|(_, a)| a),
            _ => None,
        }
    });
    if let Some(action) = action {
        action();
    }
    if SITE.with(|c| c.get()) == Some(site) {
        if ONCE.with(|c| c.get()) {
            SITE.with(|c| c.set(None));
        }
        panic!("injected fault at {site}");
    }
}

/// (章の `href`, 落とす回数の残り)。組むスレッドを選ばないように、全部のスレッドで共有する。
static CHAPTERS: Mutex<Vec<(String, usize)>> = Mutex::new(Vec::new());

/// 手放すまで、`href` の章の組版を `times` 回だけ落とす。
pub(crate) struct ArmedChapter(String);

impl Drop for ArmedChapter {
    fn drop(&mut self) {
        let mut chapters = CHAPTERS.lock().unwrap_or_else(PoisonError::into_inner);
        chapters.retain(|(href, _)| *href != self.0);
    }
}

pub(crate) fn arm_chapter(href: &str, times: usize) -> ArmedChapter {
    let mut chapters = CHAPTERS.lock().unwrap_or_else(PoisonError::into_inner);
    chapters.push((href.to_string(), times));
    ArmedChapter(href.to_string())
}

/// `href` の章に仕掛けがあれば panic する。
pub(crate) fn check_chapter(href: &str) {
    let armed = {
        let mut chapters = CHAPTERS.lock().unwrap_or_else(PoisonError::into_inner);
        chapters
            .iter_mut()
            .find(|(armed, left)| armed == href && *left > 0)
            .map(|(_, left)| *left -= 1)
            .is_some()
    };
    assert!(!armed, "injected fault in chapter {href}");
}
