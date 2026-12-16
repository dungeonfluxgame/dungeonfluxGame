use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use futures::{
    FutureExt,
    future::{Either, select},
};
use gloo_timers::future::TimeoutFuture;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::{Document, HtmlButtonElement};

use crate::qualification_verdict::{self, TerminalEvidence};

use super::callback_capacity::run_callback_capacity;
use super::callback_progress;
use super::connection_credit::{run_connection_credit, save_credit_report};
use super::pressure::run;
use super::support::{
    display, display_callback_capacity, display_connection_credit, incomplete_observation,
    save_report,
};

pub(crate) fn install(document: &Document, active: Rc<Cell<bool>>) -> Result<(), JsValue> {
    let button = document
        .get_element_by_id("qualify")
        .ok_or_else(|| JsValue::from_str("qualification button unavailable"))?
        .dyn_into::<HtmlButtonElement>()?;
    button.set_disabled(false);
    button.set_text_content(Some("Run desktop pressure qualification"));
    let capacity_document = document.clone();
    let capacity_active = active.clone();
    let credit_document = document.clone();
    let credit_active = active.clone();
    let credit_generation = Rc::new(Cell::new(0u64));
    let document = document.clone();
    let callback_button = button.clone();
    let callback = Closure::wrap(Box::new(move || {
        if active.replace(true) {
            return;
        }
        callback_button.set_disabled(true);
        let document = document.clone();
        let button = callback_button.clone();
        let active = active.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let evidence = Rc::new(RefCell::new(TerminalEvidence::default()));
            let observations =
                Rc::new(RefCell::new(callback_progress::CallbackProgress::default()));
            let measured = Rc::new(RefCell::new(None));
            let outcome = select(
                run(&document, &evidence, &observations, &measured).boxed_local(),
                TimeoutFuture::new(qualification_verdict::OWNED_RUN_DEADLINE_MS).boxed_local(),
            )
            .await;
            let result = match outcome {
                Either::Left((result, _)) => result,
                Either::Right(((), owned)) => {
                    drop(owned);
                    Err(incomplete_observation(
                        "qualification exceeded owned 30-second deadline",
                    ))
                }
            };
            if let Err(error) = result {
                let terminal = evidence.borrow().resolve(error);
                if let qualification_verdict::TerminalPresentation::Replace(mut report) =
                    qualification_verdict::present_terminal_outcome(
                        &terminal,
                        crate::BUILD_ID,
                        qualification_verdict::TerminalContext::Qualification,
                    )
                {
                    report = callback_progress::terminal_report(
                        report,
                        measured.borrow().as_ref(),
                        &observations.borrow(),
                    );
                    display(&document, &report);
                    match select(
                        save_report("qualification", &report).boxed_local(),
                        TimeoutFuture::new(1000).boxed_local(),
                    )
                    .await
                    {
                        Either::Left((Ok(()), _)) => {}
                        Either::Left((Err(error), _)) => display(
                            &document,
                            &format!("{report}\nLater report publication failed: {error}\n"),
                        ),
                        Either::Right(((), pending)) => {
                            drop(pending);
                            display(
                                &document,
                                &format!("{report}\nLater report publication timed out.\n"),
                            );
                        }
                    }
                }
            }
            button.set_disabled(false);
            active.set(false);
        });
    }) as Box<dyn FnMut()>);
    button.set_onclick(Some(callback.as_ref().unchecked_ref()));
    // Owned by this document/WASM instance for its page lifetime.
    callback.forget();
    let capacity_button = capacity_document
        .get_element_by_id("callback-capacity")
        .ok_or_else(|| JsValue::from_str("callback capacity button unavailable"))?
        .dyn_into::<HtmlButtonElement>()?;
    capacity_button.set_disabled(false);
    capacity_button.set_text_content(Some("Run receive allocation observation"));
    let callback_button = capacity_button.clone();
    let capacity_callback = Closure::wrap(Box::new(move || {
        if capacity_active.replace(true) {
            return;
        }
        callback_button.set_disabled(true);
        let document = capacity_document.clone();
        let button = callback_button.clone();
        let active = capacity_active.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let evidence = Rc::new(RefCell::new(TerminalEvidence::default()));
            let outcome = select(
                run_callback_capacity(&document, &evidence).boxed_local(),
                TimeoutFuture::new(qualification_verdict::OWNED_RUN_DEADLINE_MS).boxed_local(),
            )
            .await;
            let result = match outcome {
                Either::Left((result, _)) => result,
                Either::Right(((), owned)) => {
                    drop(owned);
                    Err(incomplete_observation(
                        "callback capacity observation exceeded owned 30-second deadline",
                    ))
                }
            };
            if let Err(error) = result {
                let terminal = evidence.borrow().resolve(error);
                match qualification_verdict::present_terminal_outcome(
                    &terminal,
                    crate::BUILD_ID,
                    qualification_verdict::TerminalContext::CallbackCapacity,
                ) {
                    qualification_verdict::TerminalPresentation::Replace(report) => {
                        display_callback_capacity(&document, &report);
                        if let Err(error) = save_report("callback-capacity", &report).await {
                            display_callback_capacity(
                                &document,
                                &format!("{report}\nLater report publication failed: {error}\n"),
                            );
                        }
                    }
                    qualification_verdict::TerminalPresentation::KeepCurrent => {}
                }
            }
            button.set_disabled(false);
            active.set(false);
        });
    }) as Box<dyn FnMut()>);
    capacity_button.set_onclick(Some(capacity_callback.as_ref().unchecked_ref()));
    // Owned by this document/WASM instance for its page lifetime.
    capacity_callback.forget();
    let credit_button = credit_document
        .get_element_by_id("connection-credit")
        .ok_or_else(|| JsValue::from_str("connection credit button unavailable"))?
        .dyn_into::<HtmlButtonElement>()?;
    credit_button.set_disabled(false);
    credit_button.set_text_content(Some("Run connection-credit stall observation"));
    let callback_button = credit_button.clone();
    let credit_callback = Closure::wrap(Box::new(move || {
        if credit_active.replace(true) {
            return;
        }
        let generation =
            (js_sys::Date::now() as u64).max(credit_generation.get().saturating_add(1));
        if generation <= credit_generation.get() {
            display_connection_credit(&credit_document, "FAIL · report generation exhausted");
            credit_active.set(false);
            return;
        }
        credit_generation.set(generation);
        callback_button.set_disabled(true);
        let document = credit_document.clone();
        let button = callback_button.clone();
        let active = credit_active.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let evidence = Rc::new(RefCell::new(TerminalEvidence::default()));
            let outcome = select(
                run_connection_credit(&document, generation, &evidence).boxed_local(),
                TimeoutFuture::new(qualification_verdict::CREDIT_REPORT_DEADLINE_MS).boxed_local(),
            )
            .await;
            let result = match outcome {
                Either::Left((result, _)) => result,
                Either::Right(((), owned)) => {
                    drop(owned);
                    Err(incomplete_observation(
                        "connection-credit observation reached its owned 30-second deadline",
                    ))
                }
            };
            if let Err(error) = result {
                let terminal = evidence.borrow().resolve(error);
                match qualification_verdict::present_terminal_outcome(
                    &terminal,
                    crate::BUILD_ID,
                    qualification_verdict::TerminalContext::ConnectionCredit,
                ) {
                    qualification_verdict::TerminalPresentation::Replace(report) => {
                        display_connection_credit(&document, &report);
                        match select(
                            save_credit_report(generation, 2, &report).boxed_local(),
                            TimeoutFuture::new(1000).boxed_local(),
                        )
                        .await
                        {
                            Either::Left((Ok(()), _)) => {}
                            Either::Left((Err(error), _)) => display_connection_credit(
                                &document,
                                &format!("{report}\nLater report publication failed: {error}\n"),
                            ),
                            Either::Right(((), pending)) => {
                                drop(pending);
                                display_connection_credit(
                                    &document,
                                    &format!("{report}\nLater report publication timed out.\n"),
                                );
                            }
                        }
                    }
                    qualification_verdict::TerminalPresentation::KeepCurrent => {}
                }
            }
            button.set_disabled(false);
            active.set(false);
        });
    }) as Box<dyn FnMut()>);
    credit_button.set_onclick(Some(credit_callback.as_ref().unchecked_ref()));
    // Owned by this document/WASM instance for its page lifetime.
    credit_callback.forget();
    Ok(())
}
