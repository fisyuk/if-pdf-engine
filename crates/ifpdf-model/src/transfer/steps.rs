//! Low-level transfer steps for extensions that add their own objects to the same target
//! transaction. The engine does not call the extension: the extension calls the steps itself, in
//! order, inside its own [`Document::batch`](crate::Document::batch) of the target, and plans and
//! writes its own between them. The first consumer is the product (form fields on page transfer,
//! merging the output intents of the inputs on assembly); the second is the command line, which
//! joins the bookmarks, names, form fields and attachments of its inputs.
//!
//!
//! # Transferring objects: [`Session`]
//!
//! 1. Before the transaction — [`Transfer::check_target`](crate::Transfer::check_target)`(target)`:
//!    a registry bound to another document gives `edit.argument`. The steps below do not check the
//!    target.
//! 2. [`Session::new`] — a session in the target transaction on the registry
//!    [`Transfer`](crate::Transfer);
//!    the numbers of new objects count from `batch.next_id()` at this moment.
//! 3. Pass 1 — the plan: [`Session::walk_live`] (a walk of a source value with copy k),
//!    [`Session::extra`] / [`Session::extra_build`] (a value that will be rewritten onto copies),
//!    [`Session::reserve`] + [`Session::fill`] (an own new object; its number is
//!    [`Session::id_of`]), [`Session::plan_form`] / [`Session::place_form`] (a copy of a field
//!    node, the R4 set). Guarantee: the numbers of new objects follow the order of places. Own
//!    objects before `finish` — only `reserve` + `fill`: a direct `batch.add` shifts the numbers,
//!    and `finish` answers `pdf.unsupported`; direct edits of `batch` — after `finish`.
//! 4. [`Session::finish`] — pass 2: the write in ascending place order, source references
//!    are rewritten by [`Rewriter`] onto copies (for R4 set members — the copy of the same k,
//!    `None` —
//!    the action is dropped and counted in the report). The result is [`Done`]: the report,
//!    warnings
//!    ([`Session::warn`]), rewritten values ([`Done::extra`]). Whether the registry copies that an
//!    entry referred to are alive in the target, `finish` does not check (it is checked by
//!    [`PagesStep::finish`], and by [`Done::check_used`] in the same batch after `finish`).
//! 5. After a successful transaction — [`Transfer::absorb`](crate::Transfer::absorb): the
//!    registry's
//!    copy map changes only here; an error in `batch` rolls back the target, the registry stays as
//!    it was. `absorb` binds the registry to `target` without checking: `target` is the document of
//!    step 1 and of the transaction, `done` is the result of a session of the same registry.
//!
//! # Transferring pages: [`PagesStep`]
//!
//! The same passes, cut for whoever adds objects to the page transfer
//! ([`Transfer::pages`](crate::Transfer::pages) — these steps in a row without insertions):
//!
//! 1. [`Transfer::prepare_pages`](crate::Transfer::prepare_pages) — before the transaction:
//!    the target (`check_target`), numbers, the insertion place, `/NeedsRendering`, the R4 set;
//!    an empty list — `None`.
//! 2. [`Transfer::plan_pages`](crate::Transfer::plan_pages) — pass 1 in the target transaction:
//!    the plan of the engine's pages and annotations and the list of widgets that the engine does
//!    not
//!    transfer ([`PagesStep::widgets`], [`PageWidget`]). Here the extension plans copies of R4 set
//!    members ([`Session::plan_form`]) — before the engine's places, so that pass 2 knows which
//!    members will have a copy.
//! 3. [`PagesStep::place`] — the engine's places (R12): pages, annotations, a walk of their values;
//!    the numbers of new pages — [`PagesStep::pages`]. Then the extension sets its own places
//!    ([`PagesStep::session`]).
//! 4. [`PagesStep::finish`] — pass 2 (the write), page tree nodes, a check of the registry copies;
//!    then the extension writes with direct `batch` edits what refers to the written copies.
//! 5. [`Transfer::absorb_pages`](crate::Transfer::absorb_pages) — after the transaction:
//!    the registry and the R11 warnings.
//!
//! As with [`Session`]: the transaction and `absorb_pages` go with the document of `prepare_pages`,
//! own
//! objects before [`PagesStep::finish`] — only `reserve` + `fill`.
//!
//! Names that serve form fields: `form_exists`, `form_copy_exists` — from the engine before the
//! extraction; `field_copy`, `plan_form`, `place_form` were introduced by the extraction. Their
//! revision is before the engine's publication.
//!
pub use super::page::PageWidget;
pub use super::walk::{Build, Done, ExtraBuild, Rewriter, Session, external, refuse_external};
pub use super::{Budget, PagesCall, PagesStep, malformed, warning};
