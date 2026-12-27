//! How the handlers and listeners of ScriptUI's windows and controls run: one call at a time, as
//! the task of the built-in that runs them ([`Task`]).
//!
//! `show()`, `close()`, `notify()` and the call that takes a palette's event each start a [`Run`],
//! which asks for the first handler's call and, when that handler has returned, goes on where it
//! was: with the next listener of the event, the event after it, the dialog's next wait or the end
//! of the close. Reached from the script's own code, each handler runs in a frame of its own, so
//! it may pause the run and wait for a dialog of its own. Between two calls a run reads again what
//! a handler may have changed. A handler that throws ends the run, which first puts back what it
//! had set ([`Run::clean`]).

use super::{
    CLOSING, HIDES, ID, ITEMS, PALETTE_ID, REGISTERED, REVISION, SELECTION, SHOWN, STOPPED, Taker, classes, containers_above, describe,
    describe_for_event, error, failed, finish, holds, holds_value, host_fn, items_of, kind_of, list_values, listeners_of, live_in, live_now, live_up,
    number_slot, same, same_items, set_open, set_palettes, set_showing, set_slot, set_taking, shut_palette, slot, still_takes, takes, update_palette,
};
use crate::heap::{Class, OBJECT_BYTES, ObjId, Object, PROP_BYTES, key};
use crate::interp::{Abrupt, HeldBytes, Interp, JsResult, Pause, Reply, Task};
use crate::value::Value;

/// What comes next in a [`Run`] or a [`Dispatch`]: a call to make, or its end.
enum Next<T> {
    /// A function, its `this` and its arguments.
    Call(Value, Value, Vec<Value>),
    Done(T),
}

/// The listeners of one element that an event runs.
struct Hearing {
    at: ObjId,
    /// Only the listeners registered with this capture flag, or all of them.
    capture: Option<bool>,
    /// The last registration on `at` when the event started.
    cutoff: f64,
    /// The listeners whose turn has not come, last first, with their registration numbers.
    left: Vec<(Value, f64)>,
    /// The bytes of `left`, in the heap limit while the listeners wait.
    _held: HeldBytes,
}

/// Which part of an event comes next. The containers are counted in [`Dispatch::above`].
enum Stage {
    /// The capturing listeners of the containers, from the outermost: this many are left.
    Capture(usize),
    /// The element's callback, such as `onClick`.
    Callback,
    /// The element's own listeners.
    Target,
    /// The other listeners of the containers, from this one out.
    Bubble(usize),
}

/// What follows an event, once its handlers have run.
#[derive(Clone, Copy)]
enum Then {
    Nothing,
    /// The `change` that follows a `changing`.
    Change,
    /// The click of the button at this place in a dialog's description, which closes the dialog
    /// when it is its default or cancel element and nothing handled the click.
    Button(usize),
}

/// An event on its way through an element's handlers and listeners: the listeners of the
/// containers above it that capture, its callback, its own listeners, then the listeners of the
/// containers that do not capture, until one stops it. An event is handled when the element had a
/// callback or a listener for it, or a capturing listener above it stopped it; listeners of the
/// containers that do not capture do not count. A container that a listener took the element out of
/// before its turn does not hear the event, and no handler runs once the palette that takes the
/// event no longer does ([`takes`]).
pub(super) struct Dispatch {
    event: ObjId,
    target: ObjId,
    ty: &'static str,
    callback: &'static str,
    taker: Taker,
    /// The containers that held the element when the event started, innermost first, each with its
    /// last registration then: a listener registered later does not hear the event.
    above: Vec<(ObjId, f64)>,
    /// The bytes of `above`, in the heap limit while the event goes on.
    _held: HeldBytes,
    /// The element's last registration when the event started.
    cutoff: f64,
    stage: Stage,
    hearing: Option<Hearing>,
    handled: bool,
    then: Then,
}

impl Dispatch {
    /// Starts the event `ty` on `target`, whose property `callback` is its handler.
    pub(super) fn new(i: &mut Interp, target: ObjId, ty: &'static str, callback: &'static str, taker: Taker) -> JsResult<Self> {
        let above = containers_above(i, target)?;
        let mut held = HeldBytes::new(i);
        held.add(i, above.len().saturating_mul(size_of::<(ObjId, f64)>()))?;
        let proto = classes(i)?.event_proto;
        i.reserve_heap(OBJECT_BYTES.saturating_add(PROP_BYTES.saturating_mul(10)))?;
        let event = i.heap.alloc_object(Object::new(Class::Ordinary, Some(proto)));
        i.temp_roots.push(Value::Object(event));
        set_open(i, event, "type", Value::str(ty))?;
        set_open(i, event, "target", Value::Object(target))?;
        set_open(i, event, "bubbles", Value::Bool(ty != "show"))?;
        set_open(i, event, "cancelable", Value::Bool(false))?;
        set_open(i, event, "detail", Value::Number(if ty == "click" { 1.0 } else { 0.0 }))?;
        let cutoff = number_slot(i, target, REGISTERED)?;
        let above = above.into_iter().map(|p| Ok((p, number_slot(i, p, REGISTERED)?))).collect::<JsResult<Vec<_>>>()?;
        if let Some(c) = i.script_ui.as_mut() {
            c.dispatching.push(event);
        }
        let stage = Stage::Capture(above.len());
        Ok(Self { event, target, ty, callback, taker, above, _held: held, cutoff, stage, hearing: None, handled: false, then: Then::Nothing })
    }

    /// Starts the click on the control `c` of `kind`: a check box turns over and a radio button
    /// turns on first. → `None` when the palette stopped taking the click.
    pub(super) fn click(i: &mut Interp, c: ObjId, kind: &str, taker: Taker) -> JsResult<Option<Self>> {
        if kind == "checkbox" {
            let on = i.get_value(&Value::Object(c), &key("value"))?.truthy();
            // A `value` getter may have disabled or hidden the box, or closed its palette.
            if taker.is_some() && !takes(i, taker)? {
                return Ok(None);
            }
            i.put(c, key("value"), Value::Bool(!on), true)?;
        } else if kind == "radiobutton" {
            i.put(c, key("value"), Value::Bool(true), true)?;
        }
        Self::new(i, c, "click", "onClick", taker).map(Some)
    }

    fn followed_by(mut self, then: Then) -> Self {
        self.then = then;
        self
    }

    /// The event's listeners on `at` that [`Hearing`] names, in the order they were added.
    fn listeners(&self, i: &Interp, at: ObjId, capture: Option<bool>, cutoff: f64) -> JsResult<Vec<(Value, f64)>> {
        Ok(listeners_of(i, at)?
            .into_iter()
            .filter(|(t, _, c, n)| super::is_type(t, self.ty) && capture.is_none_or(|want| *c == want) && *n <= cutoff)
            .map(|(_, f, _, n)| (f, n))
            .collect())
    }

    /// Makes the listeners on `at` the next ones to run, in the phase `phase`. → whether it has any.
    fn hear(&mut self, i: &mut Interp, at: ObjId, capture: Option<bool>, phase: f64, cutoff: f64) -> JsResult<bool> {
        let mut left = self.listeners(i, at, capture, cutoff)?;
        if left.is_empty() {
            return Ok(false);
        }
        left.reverse();
        let mut held = HeldBytes::new(i);
        held.add(i, left.len().saturating_mul(size_of::<(Value, f64)>()))?;
        self.hearing = Some(Hearing { at, capture, cutoff, left, _held: held });
        set_open(i, self.event, "currentTarget", Value::Object(at))?;
        set_open(i, self.event, "eventPhase", Value::Number(phase))?;
        Ok(true)
    }

    /// The next listener of the element that hears the event now. One that an earlier listener
    /// removed does not run, even when it was added again. → `None` when none is left, and
    /// [`Next::Done`] when the palette stopped taking the event.
    fn next_listener(&mut self, i: &mut Interp) -> JsResult<Option<Next<()>>> {
        let Some(mut h) = self.hearing.take() else { return Ok(None) };
        while let Some((f, n)) = h.left.pop() {
            if !self.listeners(i, h.at, h.capture, h.cutoff)?.iter().any(|(_, m)| *m == n) {
                continue;
            }
            if !takes(i, self.taker)? {
                return Ok(Some(Next::Done(())));
            }
            let at = Value::Object(h.at);
            self.hearing = Some(h);
            return Ok(Some(Next::Call(f, at, vec![Value::Object(self.event)])));
        }
        Ok(None)
    }

    /// The event's next call, or its end: whether it was handled, or `None` when the palette
    /// stopped taking it.
    fn next(&mut self, i: &mut Interp) -> JsResult<Next<Option<bool>>> {
        loop {
            match self.next_listener(i)? {
                Some(Next::Call(f, this, args)) => return Ok(Next::Call(f, this, args)),
                Some(Next::Done(())) => return Ok(Next::Done(None)),
                None => {}
            }
            let stopped = slot(i, self.event, STOPPED)?.truthy();
            match self.stage {
                Stage::Capture(_) if stopped => return Ok(Next::Done(Some(true))),
                Stage::Capture(0) => self.stage = Stage::Callback,
                Stage::Capture(n) => {
                    self.stage = Stage::Capture(n - 1);
                    self.hear_above(i, n - 1, true)?;
                }
                Stage::Callback => {
                    self.stage = Stage::Target;
                    if !takes(i, self.taker)? {
                        return Ok(Next::Done(None));
                    }
                    let f = i.get_value(&Value::Object(self.target), &key(self.callback))?;
                    // A getter for the callback may have closed the palette.
                    if !takes(i, self.taker)? {
                        return Ok(Next::Done(None));
                    }
                    if i.is_callable(&f) {
                        self.handled = true;
                        return Ok(Next::Call(f, Value::Object(self.target), Vec::new()));
                    }
                }
                Stage::Target => {
                    self.stage = Stage::Bubble(0);
                    if !takes(i, self.taker)? {
                        return Ok(Next::Done(None));
                    }
                    if self.hear(i, self.target, None, 2.0, self.cutoff)? {
                        self.handled = true;
                    }
                }
                Stage::Bubble(n) => {
                    if stopped || self.ty == "show" || n >= self.above.len() {
                        return Ok(Next::Done(Some(self.handled)));
                    }
                    self.stage = Stage::Bubble(n + 1);
                    self.hear_above(i, n, false)?;
                }
            }
        }
    }

    /// [`Self::hear`] for the container at `n` in [`Self::above`], when it still holds the element.
    fn hear_above(&mut self, i: &mut Interp, n: usize, capture: bool) -> JsResult<()> {
        let Some(&(p, cutoff)) = self.above.get(n) else { return Ok(()) };
        if containers_above(i, self.target)?.contains(&p) {
            self.hear(i, p, Some(capture), if capture { 1.0 } else { 3.0 }, cutoff)?;
        }
        Ok(())
    }

    /// The event has ended: `stopPropagation()` on it does nothing any more.
    fn end(&self, i: &mut Interp) {
        if let Some(c) = i.script_ui.as_mut()
            && let Some(n) = c.dispatching.iter().rposition(|e| *e == self.event)
        {
            c.dispatching.remove(n);
        }
    }

    fn roots(&self) -> Vec<Value> {
        let mut all = vec![Value::Object(self.event), Value::Object(self.target)];
        all.extend(self.above.iter().map(|&(p, _)| Value::Object(p)));
        if let Some((win, ev, c)) = self.taker {
            all.extend([win, ev, c].map(Value::Object));
        }
        if let Some(h) = &self.hearing {
            all.push(Value::Object(h.at));
            all.extend(h.left.iter().map(|(f, _)| f.clone()));
        }
        all
    }
}

/// The dialog a `show()` runs, with its last description's lists: its elements, the places of its
/// default and cancel elements, and each list's items.
struct Dialog {
    win: ObjId,
    nodes: ObjId,
    default: f64,
    cancel: f64,
    lists: ObjId,
}

/// Where a [`Run`] is.
enum Now {
    /// The host's `open` shows the dialog.
    Opening,
    /// The host's `wait` gives what the person did in the dialog.
    Waiting,
    /// The host's `paletteShow` shows this palette and gives its id.
    Placing(ObjId),
    /// This palette's `onShow` runs.
    Shown(ObjId),
    /// This event from the host goes to its palette.
    Taking(ObjId),
    /// The handlers of an event run.
    Event(Dispatch),
    /// This window closes with this result, unless its `onClose` refuses.
    Close(ObjId, f64),
    /// The window's `onClose` runs.
    Closing(ObjId, f64),
    /// Nothing is left but what [`After`] says.
    Over,
}

/// What a [`Run`] goes on with once its event or its close has ended.
enum After {
    Nothing,
    /// The palette's event has ended: `update()` takes waiting events again when this was so.
    Taken {
        was: bool,
    },
    /// The dialog waits for the person again.
    Dialog(Dialog),
}

/// The handlers a built-in runs, one call after another.
pub(super) struct Run {
    now: Now,
    after: After,
}

impl Run {
    fn drive(mut self: Box<Self>, i: &mut Interp, answer: Value) -> JsResult<Reply> {
        let roots = self.roots();
        i.temp_roots.extend(roots);
        match self.advance(i, answer) {
            Ok(Next::Call(f, this, args)) => Ok(Reply::Call(Pause { f, this, args, task: self })),
            Ok(Next::Done(v)) => Ok(Reply::Done(v)),
            Err(Abrupt::Throw(v)) => {
                i.temp_roots.push(v.clone());
                // A stop from the host's `end` is not masked by an error the script could catch.
                self.clean(i)?;
                Err(Abrupt::Throw(v))
            }
            Err(e) => {
                let _ = self.clean(i);
                Err(e)
            }
        }
    }

    /// Puts back what the run had set, when a handler or a host call failed. → a stop the host's
    /// `end` gave.
    fn clean(&self, i: &mut Interp) -> JsResult<()> {
        match &self.now {
            Now::Event(d) => d.end(i),
            Now::Closing(win, _) => set_in_close(i, *win, false),
            _ => {}
        }
        match &self.after {
            After::Nothing => Ok(()),
            After::Taken { was } => {
                set_taking(i, *was);
                Ok(())
            }
            After::Dialog(d) => failed(i, d.win),
        }
    }

    /// Goes on with `answer`, the result of the last call, to the next call or the end.
    fn advance(&mut self, i: &mut Interp, mut answer: Value) -> JsResult<Next<Value>> {
        loop {
            match self.now {
                Now::Opening => {
                    let win = self.dialog()?.win;
                    self.now = Now::Event(Dispatch::new(i, win, "show", "onShow", None)?);
                }
                Now::Waiting => {
                    let (win, nodes) = (self.dialog()?.win, self.dialog()?.nodes);
                    let Some(ev) = answer.as_object() else { return Err(Abrupt::Internal("the host gave show no event".into())) };
                    self.now = Now::Over;
                    match event_name(i, ev)?.as_str() {
                        "close" => self.now = Now::Close(win, 0.0),
                        event => self.take(i, win, nodes, ev, event)?,
                    }
                }
                Now::Placing(win) => {
                    if !matches!(answer, Value::Number(_)) {
                        return Err(Abrupt::Internal("the host gave the palette no id".into()));
                    }
                    set_slot(i, win, PALETTE_ID, answer.clone())?;
                    if !classes(i)?.palettes.contains(&win) {
                        set_palettes(i, |p| p.push(win));
                    }
                    set_slot(i, win, SHOWN, Value::Bool(true))?;
                    i.put(win, key("visible"), Value::Bool(true), true)?;
                    self.now = Now::Shown(win);
                    let f = i.get_value(&Value::Object(win), &key("onShow"))?;
                    if i.is_callable(&f) {
                        return Ok(Next::Call(f, Value::Object(win), Vec::new()));
                    }
                }
                Now::Shown(win) => {
                    update_palette(i, win)?;
                    self.now = Now::Over;
                }
                Now::Taking(ev) => {
                    self.now = Now::Over;
                    self.deliver(i, ev)?;
                }
                Now::Event(ref mut d) => match d.next(i)? {
                    Next::Call(f, this, args) => return Ok(Next::Call(f, this, args)),
                    Next::Done(handled) => {
                        d.end(i);
                        let (c, taker, then) = (d.target, d.taker, d.then);
                        self.now = Now::Over;
                        self.follow(i, c, taker, then, handled)?;
                    }
                },
                Now::Close(win, result) => {
                    self.now = Now::Closing(win, result);
                    set_in_close(i, win, true);
                    let f = i.get_value(&Value::Object(win), &key("onClose"))?;
                    if i.is_callable(&f) {
                        return Ok(Next::Call(f, Value::Object(win), Vec::new()));
                    }
                    answer = Value::Undefined;
                }
                Now::Closing(win, result) => {
                    set_in_close(i, win, false);
                    self.now = Now::Over;
                    if matches!(answer, Value::Bool(false)) {
                        // A `close()` of a dialog that `onClose` calls belongs to the close it
                        // refuses.
                        set_slot(i, win, CLOSING, Value::Undefined)?;
                    } else if matches!(self.after, After::Dialog(_)) {
                        return finish(i, win, result).map(Next::Done);
                    } else {
                        shut_palette(i, win)?;
                    }
                }
                Now::Over => match &self.after {
                    After::Nothing => return Ok(Next::Done(Value::Undefined)),
                    After::Taken { was } => {
                        set_taking(i, *was);
                        return Ok(Next::Done(Value::Undefined));
                    }
                    After::Dialog(d) => {
                        let win = d.win;
                        if let Some(desc) = self.wait_again(i, win)? {
                            return Ok(Next::Call(host_fn(i, "wait")?, Value::Undefined, vec![desc]));
                        }
                    }
                },
            }
        }
    }

    fn dialog(&self) -> JsResult<&Dialog> {
        match &self.after {
            After::Dialog(d) => Ok(d),
            _ => Err(Abrupt::Internal("show lost its dialog".into())),
        }
    }

    /// Closes the dialog when a handler asked to, or describes it for the host's `wait`. → the
    /// description, or `None` when the dialog closes.
    fn wait_again(&mut self, i: &mut Interp, win: ObjId) -> JsResult<Option<Value>> {
        i.use_fuel()?;
        if let Value::Number(result) = slot(i, win, CLOSING)? {
            set_slot(i, win, CLOSING, Value::Undefined)?;
            self.now = Now::Close(win, result);
            return Ok(None);
        }
        let (desc, nodes, default, cancel, lists) = describe(i, win)?;
        // A getter that `describe` ran may have closed the dialog.
        if matches!(slot(i, win, CLOSING)?, Value::Number(_)) {
            return Ok(None);
        }
        i.temp_roots.extend([desc.clone(), Value::Object(nodes), Value::Object(lists)]);
        self.after = After::Dialog(Dialog { win, nodes, default, cancel, lists });
        self.now = Now::Waiting;
        Ok(Some(desc))
    }

    /// What follows an event of the control `c`, which was `handled` or, for `None`, dropped.
    fn follow(&mut self, i: &mut Interp, c: ObjId, taker: Taker, then: Then, handled: Option<bool>) -> JsResult<()> {
        match (then, handled) {
            (Then::Change, Some(_)) => self.now = Now::Event(Dispatch::new(i, c, "change", "onChange", taker)?),
            (Then::Button(id), Some(false)) => {
                let After::Dialog(d) = &self.after else { return Ok(()) };
                let is = |n: f64| n == id as f64;
                let result = if is(d.default) {
                    1.0
                } else if is(d.cancel) {
                    2.0
                } else {
                    return Ok(());
                };
                // A listener above the button that closed the dialog gives the result.
                if matches!(slot(i, d.win, CLOSING)?, Value::Undefined) {
                    set_slot(i, d.win, CLOSING, Value::Number(result))?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Gives the host's event `ev` (`{palette, event, id, value, element}`) to its palette the way a
    /// dialog takes the person's event. An event for a palette that has closed does nothing.
    fn deliver(&mut self, i: &mut Interp, ev: ObjId) -> JsResult<()> {
        let id = slot(i, ev, "palette")?;
        let palettes = classes(i)?.palettes;
        let mut win = None;
        for p in palettes {
            if matches!((slot(i, p, PALETTE_ID)?, &id), (Value::Number(a), Value::Number(b)) if a == *b) {
                win = Some(p);
            }
        }
        let Some(win) = win else { return Ok(()) };
        i.temp_roots.push(Value::Object(win));
        // A hide from here on, even one a later show() follows, ends the palette's hold on the event.
        let hides = number_slot(i, win, HIDES)?;
        set_slot(i, ev, HIDES, Value::Number(hides))?;
        let event = event_name(i, ev)?;
        if event == "close" {
            if !in_close(i, win) {
                self.now = Now::Close(win, 0.0);
            }
            return Ok(());
        }
        let (desc, nodes, ..) = describe_for_event(i, win, id)?;
        // A getter read in the description may have closed the palette.
        if !still_takes(i, win, ev)? {
            return Ok(());
        }
        i.temp_roots.push(desc.clone());
        i.temp_roots.push(Value::Object(nodes));
        let held = list_values(i, nodes)?;
        // The host gives the control's id, which is found again in the palette as it is now: a
        // getter read in the description may have added or removed a control before it.
        let at = match slot(i, ev, "element")? {
            Value::Number(element) => {
                let mut at = None;
                for (n, v) in held.iter().enumerate().skip(1) {
                    if let Some(c) = v.as_object()
                        && number_slot(i, c, ID)? == element
                    {
                        at = Some(n);
                        break;
                    }
                }
                at
            }
            _ => match slot(i, ev, "id")? {
                Value::Number(n) if n >= 1.0 && n.fract() == 0.0 => Some(n as usize),
                _ => None,
            },
        };
        // A getter read in the description may also have removed the control after the
        // description listed it: no handler runs for it.
        let gone = match at.filter(|&n| n >= 1 && n < held.len()) {
            Some(n) => match held[n].as_object() {
                Some(c) => !holds(i, win, c)?,
                None => false,
            },
            None => true,
        };
        let Some(at) = at.filter(|_| !gone) else {
            return Err(error(i, "a palette event names a control the palette no longer holds"));
        };
        // A getter read in the description may have disabled or hidden the control, or a
        // container above it: the event is dropped, as the host drops one for such a control.
        if !live_in(i, &desc, at)? {
            return Ok(());
        }
        // A getter read later in the description may have disabled or hidden the control or a
        // container above it after the description recorded it: read the states again without
        // running a getter, and drop the event unless they are all live.
        if !live_now(i, &desc, &held, at)? || !still_takes(i, win, ev)? || !holds_value(i, win, &held, at)? {
            return Ok(());
        }
        set_slot(i, ev, "id", Value::Number(at as f64))?;
        self.take(i, win, nodes, ev, &event)
    }

    /// Takes a click or a change the host gave in `ev` for control `id` of `nodes` (a description's
    /// list of elements): the control takes it, and its handlers run next. A dialog's button
    /// without `onClick` and without a `click` listener of its own asks to close it with 1 when it
    /// is the default element and 2 when it is the cancel element. No handler or listener of a
    /// palette runs once a getter, a setter or an earlier handler of the event closed the palette
    /// or took the control out of it.
    fn take(&mut self, i: &mut Interp, win: ObjId, nodes: ObjId, ev: ObjId, event: &str) -> JsResult<()> {
        let id = match slot(i, ev, "id")? {
            Value::Number(n) if n >= 0.0 && n.fract() == 0.0 => n as usize,
            _ => return Err(Abrupt::Internal("the host gave show an event without a control".into())),
        };
        let nodes = list_values(i, nodes)?;
        let Some((c, kind)) = nodes.get(id).map(|v| kind_of(i, v)).transpose()?.flatten() else {
            return Err(Abrupt::Internal("the host gave show an event for a control the dialog does not hold".into()));
        };
        let value = slot(i, ev, "value")?;
        let shown_lists = match &self.after {
            After::Dialog(d) => Some(d.lists),
            _ => None,
        };
        let taker = if shown_lists.is_some() { None } else { Some((win, ev, c)) };
        match event {
            "click" => {
                let Some(d) = Dispatch::click(i, c, &kind, taker)? else { return Ok(()) };
                self.now = Now::Event(d.followed_by(if kind == "button" { Then::Button(id) } else { Then::Nothing }));
            }
            "change" => match kind.as_str() {
                "edittext" | "slider" => {
                    i.put(c, key(if kind == "slider" { "value" } else { "text" }), value, true)?;
                    self.now = Now::Event(Dispatch::new(i, c, "changing", "onChanging", taker)?.followed_by(Then::Change));
                }
                _ => {
                    let n = match value {
                        Value::Number(n) => n,
                        _ => -1.0,
                    };
                    match shown_lists {
                        // The index is into the items the person saw.
                        Some(lists) => {
                            let shown = list_values(i, lists)?.get(id).cloned().unwrap_or(Value::Undefined);
                            if !same(&slot(i, c, ITEMS)?, &shown) {
                                return Err(error(i, "show: a list's items changed before the person's choice was taken"));
                            }
                        }
                        // A palette's list may have changed while the event waited: the host gives
                        // the items the person saw and the list's revision then.
                        // The revision is read after the texts, whose getters may change the list.
                        None => {
                            let same = same_items(i, c, &slot(i, ev, "items")?)?;
                            let revised = match slot(i, ev, "revision")? {
                                Value::Number(r) => r != number_slot(i, c, REVISION)?,
                                _ => false,
                            };
                            // An item's text getter may have closed the palette, and its `onClose`
                            // may have changed the list: the event is then dropped, not refused.
                            if !still_takes(i, win, ev)? {
                                return Ok(());
                            }
                            // A getter may have removed the list, which changes neither its
                            // revision nor the palette.
                            if !holds(i, win, c)? {
                                return Err(error(i, "a palette event names a control the palette no longer holds"));
                            }
                            // An item's text getter may have disabled or hidden the list, or a
                            // group above it: the event is then dropped, as for a click.
                            if !live_up(i, win, c)? {
                                return Ok(());
                            }
                            if revised || !same || (n >= 0.0 && n as usize >= items_of(i, c)?.len()) {
                                return Err(error(i, "a palette's list changed before the person's choice was taken"));
                            }
                        }
                    }
                    set_slot(i, c, SELECTION, Value::Number(n))?;
                    self.now = Now::Event(Dispatch::new(i, c, "change", "onChange", taker)?);
                }
            },
            _ => return Err(Abrupt::Internal(format!("the host gave show the event {event}"))),
        }
        Ok(())
    }
}

impl Task for Run {
    fn resume(self: Box<Self>, i: &mut Interp, answer: Value) -> JsResult<Reply> {
        self.drive(i, answer)
    }

    fn failed(self: Box<Self>, i: &mut Interp) -> JsResult<()> {
        self.clean(i)
    }

    fn roots(&self) -> Vec<Value> {
        let mut all = match &self.now {
            Now::Event(d) => d.roots(),
            Now::Placing(o) | Now::Shown(o) | Now::Taking(o) | Now::Close(o, _) | Now::Closing(o, _) => vec![Value::Object(*o)],
            Now::Opening | Now::Waiting | Now::Over => Vec::new(),
        };
        if let After::Dialog(d) = &self.after {
            all.extend([d.win, d.nodes, d.lists].map(Value::Object));
        }
        all
    }
}

/// The name of the host's event `ev`.
fn event_name(i: &Interp, ev: ObjId) -> JsResult<String> {
    Ok(match slot(i, ev, "event")? {
        Value::String(s) => s.to_rust_string(),
        _ => String::new(),
    })
}

/// Does the window's `onClose` run now?
fn in_close(i: &Interp, win: ObjId) -> bool {
    i.script_ui.as_ref().is_some_and(|c| c.in_close.contains(&win))
}

fn set_in_close(i: &mut Interp, win: ObjId, on: bool) {
    if let Some(c) = i.script_ui.as_mut() {
        if on {
            c.in_close.push(win);
        } else if let Some(n) = c.in_close.iter().rposition(|o| *o == win) {
            c.in_close.remove(n);
        }
    }
}

/// `show()` on the dialog `win`: gives its description to the host's `open`, then runs its `show`
/// event and the events the host's `wait` gives, until it closes.
pub(super) fn show_dialog(i: &mut Interp, win: ObjId) -> JsResult<Reply> {
    set_showing(i, Some(win));
    let opened: JsResult<Pause> = (|| {
        set_slot(i, win, CLOSING, Value::Undefined)?;
        let (desc, nodes, default, cancel, lists) = describe(i, win)?;
        i.temp_roots.extend([desc.clone(), Value::Object(nodes), Value::Object(lists)]);
        let run = Run { now: Now::Opening, after: After::Dialog(Dialog { win, nodes, default, cancel, lists }) };
        Ok(Pause { f: host_fn(i, "open")?, this: Value::Undefined, args: vec![desc], task: Box::new(run) })
    })();
    if opened.is_err() {
        set_showing(i, None);
    }
    opened.map(Reply::Call)
}

/// `show()` on the palette `win`: the host shows its description at once, then `onShow` runs, and
/// `show()` returns `undefined` without waiting for the person.
pub(super) fn show_palette(i: &mut Interp, win: ObjId) -> JsResult<Reply> {
    let (desc, ..) = describe(i, win)?;
    let id = slot(i, win, PALETTE_ID)?;
    i.temp_roots.push(desc.clone());
    let run = Run { now: Now::Placing(win), after: After::Nothing };
    Ok(Reply::Call(Pause { f: host_fn(i, "paletteShow")?, this: Value::Undefined, args: vec![desc, id], task: Box::new(run) }))
}

/// Closes the palette `win` once its `onClose` allows it ([`shut_palette`]). A `close()` while its
/// `onClose` runs does nothing more.
pub(super) fn close_palette(i: &mut Interp, win: ObjId) -> JsResult<Reply> {
    if in_close(i, win) {
        return Ok(Reply::Done(Value::Undefined));
    }
    Box::new(Run { now: Now::Close(win, 0.0), after: After::Nothing }).drive(i, Value::Undefined)
}

/// Runs the handlers of the event `d`, which no palette or dialog waits for.
pub(super) fn dispatch(i: &mut Interp, d: Dispatch) -> JsResult<Reply> {
    Box::new(Run { now: Now::Event(d), after: After::Nothing }).drive(i, Value::Undefined)
}

/// The task that gives the event `ev`, which an `update()` took, to its palette.
pub(super) fn taken(ev: ObjId) -> Box<dyn Task> {
    Box::new(Run { now: Now::Taking(ev), after: After::Nothing })
}

/// `Window.__vcPaletteEvent()`, which the run of a palette's handler calls: takes the event from the
/// host's `paletteEvent` and gives it to the palette the way a dialog takes the person's event. The
/// host gets every palette's controls once the run ends ([`crate::Realm::refresh_script_ui`]). An
/// event for a palette that has closed does nothing.
pub(super) fn palette_event(i: &mut Interp, _: Value, _: &[Value]) -> JsResult<Reply> {
    let f = host_fn(i, "paletteEvent")?;
    let answer = i.call(&f, &Value::Undefined, &[])?;
    let Some(ev) = answer.as_object() else { return Ok(Reply::Done(Value::Undefined)) };
    // An `update()` that a handler calls while this event runs takes no waiting event, so a later
    // event does not run before this one has finished.
    let was = classes(i)?.taking;
    set_taking(i, true);
    Box::new(Run { now: Now::Taking(ev), after: After::Taken { was } }).drive(i, Value::Undefined)
}
