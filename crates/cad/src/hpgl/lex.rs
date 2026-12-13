//! Shared HP-GL byte lexer; drawing interpretation remains local.
use std::ops::{Deref, DerefMut};

use craft_plotter::hpgl::lex::Lexer as SharedLexer;
pub(super) use craft_plotter::hpgl::lex::{ETX, Pe, PeItem};

/// Keep the input available to inspect parameter boundaries while using the shared lexer.
pub(super) struct Lexer<'a> {
    shared: SharedLexer<'a>,
    bytes: &'a [u8],
}

impl<'a> Lexer<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self { shared: SharedLexer::new(bytes), bytes }
    }

    /// Skip parameters as the shared lexer does, recording whether any numbers were read.
    pub(super) fn params_have_numbers(&mut self) -> bool {
        let mut any = false;
        loop {
            while self.shared.number().is_some() {
                any = true;
            }
            if self.bytes.get(self.shared.pos()) != Some(&b'"') {
                return any;
            }
            self.shared.quoted();
        }
    }
}

impl<'a> Deref for Lexer<'a> {
    type Target = SharedLexer<'a>;

    fn deref(&self) -> &Self::Target {
        &self.shared
    }
}

impl DerefMut for Lexer<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.shared
    }
}
