//! One left overlay whose expanded pixels fade beneath its persistent strip.
//! It stays non-modal in the top layer above the shared page veil, so the
//! right-side Spice overlay can stand open beside it.

use super::*;
use crate::browser::overlay;

/// The sheet's shadow fades with it; that fade's end is the close boundary.
const FADE: &str = "box-shadow";
/// A press inside any of these leaves the sheet open: the sheet itself, a
/// dialog or popover raised over it, the Spice overlay beside it, and the
/// launcher that opens that overlay.
const COMPANIONS: &str = "dialog, [popover], .app-sidebar-layer, .app-spice-button";

pub(super) struct Presentation {
    pub expanded: bool,
    pub visible: bool,
    pub closing: bool,
    pub finish: Callback<()>,
    pub open: Callback<()>,
    pub close: Callback<()>,
}

#[hook]
pub(super) fn use_presentation(
    anchor: &NodeRef,
    dialog: &NodeRef,
    requested: UseStateHandle<bool>,
) -> Presentation {
    let expanded = use_state_eq(|| false);
    let presented = use_state_eq(|| false);
    {
        let expanded = expanded.clone();
        let presented = presented.clone();
        use_effect_with(*requested, move |requested| {
            if *requested {
                expanded.set(true);
            } else {
                presented.set(false);
            }
        });
    }
    let finish = {
        let expanded = expanded.clone();
        let presented = presented.clone();
        Callback::from(move |()| {
            expanded.set(false);
            presented.set(false);
        })
    };
    let closing = *expanded && !*requested;
    overlay::use_present(*requested && *expanded && !*presented, presented.clone());
    overlay::use_close_transition(
        closing,
        *expanded && !overlay::reduced_motion(),
        dialog.clone(),
        FADE,
        finish.clone(),
    );
    use_dialog(anchor, dialog, *expanded);
    let close = {
        let requested = requested.clone();
        Callback::from(move |()| requested.set(false))
    };
    let open = {
        let requested = requested.clone();
        Callback::from(move |()| {
            if !closing {
                requested.set(true);
            }
        })
    };
    let dismissible = *expanded && !closing;
    overlay::use_escape_owner(dismissible, close.clone());
    use_outside_press(dismissible, close.clone());
    Presentation {
        expanded: *expanded,
        visible: *requested && *presented,
        closing,
        finish,
        open,
        close,
    }
}

pub(super) struct Continuation {
    pub launcher: NodeRef,
    pub close: Callback<()>,
    pub keydown: Callback<KeyboardEvent>,
    pub blur: Callback<FocusEvent>,
}

/// A send that stays on this view returns focus to the visible launcher,
/// never the hidden editor. Typing there is a continuation only until blur.
#[hook]
pub(super) fn use_continuation(
    sheet: &Presentation,
    dialog: &NodeRef,
    requested: bool,
) -> Continuation {
    let launcher = use_node_ref();
    let armed = use_state_eq(|| false);
    let close = {
        let (close, finish) = (sheet.close.clone(), sheet.finish.clone());
        let armed = armed.clone();
        Callback::from(move |()| {
            if requested {
                armed.set(true);
                close.emit(());
                finish.emit(());
            }
        })
    };
    {
        let launcher = launcher.clone();
        let dialog = dialog.clone();
        let armed = armed.clone();
        use_effect_with((*armed, sheet.expanded), move |&(armed_now, expanded)| {
            if armed_now && !expanded && !focus_launcher(&launcher, &dialog) {
                armed.set(false);
            }
        });
    }
    let keydown = {
        let armed = armed.clone();
        let dialog = dialog.clone();
        let open = sheet.open.clone();
        Callback::from(move |event: KeyboardEvent| {
            if *armed && !requested && resume_typing(&dialog, &event) {
                armed.set(false);
                open.emit(());
            }
        })
    };
    let blur = Callback::from(move |_: FocusEvent| armed.set(false));
    Continuation {
        launcher,
        close,
        keydown,
        blur,
    }
}

fn focus_launcher(launcher: &NodeRef, dialog: &NodeRef) -> bool {
    let Some(launcher) = launcher.cast::<web_sys::Element>() else {
        return false;
    };
    let Some(document) = launcher.owner_document() else {
        return false;
    };
    if overlay::native_modal_open(&document)
        || document.active_element().is_some_and(|active| {
            active != launcher
                && active.tag_name() != "BODY"
                && !dialog
                    .cast::<web_sys::Element>()
                    .is_some_and(|dialog| dialog.contains(Some(&active)))
        })
    {
        return false;
    }
    overlay::return_focus(&launcher);
    document.active_element().as_ref() == Some(&launcher)
}

fn resume_typing(dialog: &NodeRef, event: &KeyboardEvent) -> bool {
    let key = event.key();
    // Keep Space and Enter as ordinary button activation.
    if key == " "
        || key.chars().count() != 1
        || event.default_prevented()
        || event.is_composing()
        || event.ctrl_key()
        || event.meta_key()
        || event.alt_key()
    {
        return false;
    }
    let Some(editor) = dialog
        .cast::<web_sys::Element>()
        .as_ref()
        .and_then(primary_editor)
    else {
        return false;
    };
    event.prevent_default();
    let mut text = editor.value();
    text.push_str(&key);
    editor.set_value(&text);
    crate::browser::watchband::announce_value(&editor);
    true
}

fn primary_editor(dialog: &web_sys::Element) -> Option<web_sys::HtmlTextAreaElement> {
    dialog
        .query_selector(".draft-context .draft-context-editor textarea")
        .ok()??
        .dyn_into()
        .ok()
}

/// A press anywhere but the sheet and its companions dismisses it. The shared
/// veil supplies the visible target; this also covers raised companion edges.
#[hook]
fn use_outside_press(active: bool, close: Callback<()>) {
    use_effect_with(active, move |&active| {
        let registration = active
            .then(|| {
                let document = web_sys::window()?.document()?;
                let pressed = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::Event)>::new(
                    move |event: web_sys::Event| {
                        let inside = event
                            .target()
                            .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
                            .and_then(|target| target.closest(COMPANIONS).ok().flatten())
                            .is_some();
                        if !inside {
                            close.emit(());
                        }
                    },
                );
                document
                    .add_event_listener_with_callback(
                        "pointerdown",
                        pressed.as_ref().unchecked_ref(),
                    )
                    .ok()?;
                Some((document, pressed))
            })
            .flatten();
        move || {
            if let Some((document, pressed)) = registration {
                let _ = document.remove_event_listener_with_callback(
                    "pointerdown",
                    pressed.as_ref().unchecked_ref(),
                );
            }
        }
    });
}

/// Show a manual popover once, reflectively as the toasts do, so the build
/// needs no unstable `web-sys` flag.
fn show_popover(element: &web_sys::Element) {
    if element.matches(":popover-open").unwrap_or(true) {
        return;
    }
    if let Ok(show) = js_sys::Reflect::get(element, &wasm_bindgen::JsValue::from_str("showPopover"))
        && let Ok(show) = show.dyn_into::<js_sys::Function>()
    {
        let _ = show.call0(element);
    }
}

#[hook]
fn use_dialog(anchor: &NodeRef, dialog: &NodeRef, expanded: bool) {
    let anchor = anchor.clone();
    let dialog = dialog.clone();
    use_effect_with(expanded, move |&expanded| {
        let align = {
            let anchor = anchor.clone();
            let dialog = dialog.clone();
            move || {
                if let Some(anchor) = anchor.cast::<web_sys::HtmlElement>()
                    && let Some(dialog) = dialog.cast::<web_sys::HtmlDialogElement>()
                {
                    let rect = anchor.get_bounding_client_rect();
                    let Some(root) = anchor
                        .owner_document()
                        .and_then(|document| document.document_element())
                    else {
                        return;
                    };
                    // With a definite width and both insets, CSS keeps the
                    // inline-start edge: left in LTR, right in RTL. The sheet
                    // can widen inward without moving its laid-out editor.
                    for (name, value) in [
                        ("left", rect.left()),
                        ("right", f64::from(root.client_width()) - rect.right()),
                        ("top", rect.top()),
                        ("--app-compose-anchor-width", rect.width()),
                    ] {
                        let _ = dialog.style().set_property(name, &format!("{value}px"));
                    }
                }
            }
        };
        align();
        let observed = anchor.cast::<web_sys::Element>().and_then(|anchor| {
            let resized = wasm_bindgen::closure::Closure::<dyn FnMut()>::new(align);
            let observer = web_sys::ResizeObserver::new(resized.as_ref().unchecked_ref()).ok()?;
            observer.observe(&anchor);
            Some((observer, resized))
        });
        if let Some(dialog) = dialog.cast::<web_sys::HtmlDialogElement>() {
            show_popover(&dialog);
            if expanded {
                if let Some(target) = primary_editor(&dialog) {
                    let _ = target.focus();
                }
            } else if let Ok(Some(focused)) = dialog.query_selector(":focus")
                && let Some(focused) = focused.dyn_ref::<web_sys::HtmlElement>()
            {
                // A closed sheet holds no focus: its strip opens it.
                let _ = focused.blur();
            }
        }
        move || {
            if let Some((observer, _)) = &observed {
                observer.disconnect();
            }
            drop(observed);
        }
    });
}
