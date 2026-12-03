//! Keep the driver's private settings in this print dialog and scope them to its exact queue.

use std::collections::HashMap;

use craft::print::Duplex as DriverDuplex;

use crate::print::{DriverJob, DriverSettings};

#[derive(Default)]
pub(super) struct Draft {
    by_queue: HashMap<String, Queue>,
}

#[derive(Default)]
struct Queue {
    applied: Option<DriverSettings>,
    refusal: Option<String>,
}

impl Draft {
    pub(super) fn open(&mut self, printer: &str, dialog: impl FnOnce(&mut DriverJob) -> Result<bool, String>) -> Result<(), String> {
        let queue = self.by_queue.entry(printer.to_owned()).or_default();
        let mut job = DriverJob { printer: Some(printer.to_owned()), driver_settings: queue.applied.clone(), ..DriverJob::default() };
        let result = match dialog(&mut job) {
            Ok(false) => return Ok(()),
            Ok(true) => job
                .driver_settings
                .filter(|settings| settings.printer() == printer)
                .ok_or_else(|| tl!("The printer did not return properties for this queue").to_string()),
            Err(error) => Err(error),
        };
        match result {
            Ok(settings) => {
                queue.applied = Some(settings);
                queue.refusal = None;
                Ok(())
            }
            Err(error) => {
                queue.refusal = Some(error.clone());
                Err(error)
            }
        }
    }

    pub(super) fn for_job(&self, printer: &str) -> Result<Option<&DriverSettings>, String> {
        let Some(queue) = self.by_queue.get(printer) else { return Ok(None) };
        if let Some(error) = &queue.refusal {
            return Err(error.clone());
        }
        Ok(queue.applied.as_ref())
    }

    pub(super) fn summary(&self, printer: &str) -> String {
        match self.for_job(printer) {
            Err(error) => error,
            Ok(Some(settings)) => {
                let choices = settings.choices();
                let color = match choices.grayscale {
                    Some(true) => tl!("Grayscale"),
                    Some(false) => tl!("Color"),
                    None => tl!("Printer default"),
                };
                let sides = match choices.duplex {
                    Some(DriverDuplex::Off) => tl!("One-sided"),
                    Some(DriverDuplex::LongEdge) => tl!("Two-sided, long edge"),
                    Some(DriverDuplex::ShortEdge) => tl!("Two-sided, short edge"),
                    _ => tl!("Printer default"),
                };
                crate::i18n::fmt(tl!("Job properties: {color}, {sides}"), &[("color", color), ("sides", sides)])
            }
            Ok(None) => String::new(),
        }
    }
}
