use std::cell::Cell;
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
