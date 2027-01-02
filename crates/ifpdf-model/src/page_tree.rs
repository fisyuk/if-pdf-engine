//! A read-only view of the page tree and a page insertion hook: the pieces a product needs to write
//! its own page tree edits (rotation, reorder, new pages) over the engine's open view.
//!
//! The view borrows the document, so no edit can happen while it lives. A [`TreeEntry`] of one
//! view means nothing in another view or after an edit; that is documented, not checked.
//!
//! The engine's own page tree edits read and refuse with the functions here ([`dict_of`],
//! [`kids_of`], [`page_of`], [`check_range`], [`distinct`], [`null_kids_refusal`],
//! [`page_labels_warning`]), so a product's edit gives the same refusals and texts.
use ifpdf_cos::{Error, ObjId, Object};

use crate::document::Document;
use crate::edit::{Batch, Holders, Reads, Shape, argument, plan_insert, record_value, write_nodes};
use crate::tree::{ATTRIBUTES, CROP, MEDIA, RESOURCES, ROTATE, Raw};

pub use crate::edit::{
    check_range, dict_of, distinct, kids_of, null_kids_refusal, number_object, page_labels_warning,
    page_of, rect_object,
};

/// An inheritable page attribute (ISO 32000-2, Table 30; §7.7.3.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Inheritable {
    Resources,
    MediaBox,
    CropBox,
    Rotate,
}

impl Inheritable {
    /// The key name without the slash, e.g. `MediaBox`.
    pub fn name(self) -> &'static str {
        ATTRIBUTES.get(self.index()).copied().unwrap_or_default()
    }

    /// The attribute index of the open view.
    fn index(self) -> usize {
        match self {
            Inheritable::Resources => RESOURCES,
            Inheritable::MediaBox => MEDIA,
            Inheritable::CropBox => CROP,
            Inheritable::Rotate => ROTATE,
        }
    }
}

/// A node or a leaf of the page tree as the open view holds it. Opaque: valid only for the
/// [`PageTree`] that gave it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TreeEntry(usize);

/// The read-only view of the page tree ([`Document::page_tree`]).
pub struct PageTree<'d> {
    shape: Shape<'d>,
    holders: Holders,
    doc: &'d Document,
}

impl Document {
    /// What the holders of inherited values are found by outside a transaction.
    pub(crate) fn reads<'r>(&'r self, holders: &'r Holders) -> Reads<'r> {
        Reads {
            store: &self.store,
            ends: &self.ends,
            holders,
        }
    }
}

impl PageTree<'_> {
    /// The root node.
    pub fn root(&self) -> TreeEntry {
        TreeEntry(0)
    }

    /// The leaf of page `number` and its object number. A number outside the pages is
    /// `edit.argument`; a page that stands in the tree more than once, or whose dictionary is
    /// direct in `/Kids`, is `pdf.unsupported`.
    pub fn page(&self, number: usize) -> Result<(TreeEntry, ObjId), Error> {
        let (record, id) = self.shape.page(number)?;
        Ok((TreeEntry(record), id))
    }

    /// The node whose `/Kids` first holds `entry`; the root has none (`pdf.malformed`).
    pub fn parent_of(&self, entry: TreeEntry) -> Result<TreeEntry, Error> {
        self.shape.parent_of(entry.0).map(TreeEntry)
    }

    /// The object number of a node; a node that is a direct dictionary is `pdf.unsupported`.
    pub fn node_id(&self, node: TreeEntry) -> Result<ObjId, Error> {
        self.shape.node_id(node.0)
    }

    /// The children of a node in `/Kids` order, repeats included; a leaf has none.
    pub fn kids(&self, node: TreeEntry) -> impl Iterator<Item = TreeEntry> + '_ {
        self.shape.kids(node.0).iter().map(|kid| TreeEntry(*kid))
    }

    /// Whether `entry` is a node (it has `/Kids`), not a leaf.
    pub fn is_node(&self, entry: TreeEntry) -> bool {
        self.shape.is_node(entry.0)
    }

    /// Whether `entry` itself holds `key` with a value that is not passed to its children (a
    /// passed value, such as `/Rotate null`, does not hold).
    pub fn holds(&self, entry: TreeEntry, key: Inheritable) -> bool {
        self.shape
            .holds(entry.0, key.index(), self.doc.reads(&self.holders))
    }

    /// The nearest entry from `node` up to the root that holds `key` ([`PageTree::holds`]): the
    /// entry a page under `node` takes the attribute from, as [`crate::Page`] does.
    pub fn source(&self, node: TreeEntry, key: Inheritable) -> Option<TreeEntry> {
        self.shape
            .source(node.0, key.index(), self.doc.reads(&self.holders))
            .map(TreeEntry)
    }

    /// The open view's copy of the value of `key` in `entry`, when the view keeps one (a number,
    /// name, `null`, reference or short array); `None` otherwise.
    pub fn raw_value(&self, entry: TreeEntry, key: Inheritable) -> Option<&Object> {
        match self.shape.raw(entry.0, key.index()) {
            Some(Raw::Value(object)) => Some(object),
            _ => None,
        }
    }

    /// The value of `key` in `entry` as it lies in the file (a reference as a reference).
    pub fn value(&self, entry: TreeEntry, key: Inheritable) -> Result<Option<Object>, Error> {
        record_value(self.doc, entry.0, key.name().as_bytes())
    }
}

/// The place [`Document::insert_with`] inserts at: the node whose `/Kids` takes the new pages.
#[derive(Clone, Copy, Debug)]
pub struct InsertPlace {
    node: ObjId,
    crop: bool,
    rotate: bool,
}

impl InsertPlace {
    /// The node the new pages go into: their `/Parent`.
    pub fn node(&self) -> ObjId {
        self.node
    }

    /// Whether the node or an ancestor gives `/CropBox` to its pages.
    pub fn crop_given(&self) -> bool {
        self.crop
    }

    /// Whether the node or an ancestor gives `/Rotate` to its pages.
    pub fn rotate_given(&self) -> bool {
        self.rotate
    }
}

impl Document {
    /// The read-only view of the page tree.
    pub fn page_tree(&self) -> PageTree<'_> {
        PageTree {
            shape: Shape::new(&self.tree),
            holders: Holders::default(),
            doc: self,
        }
    }

    /// Insert pages made by `add` so that they get the numbers `at…`: before page `at` into its
    /// node, with `at = page_count() + 1` after the last page into its node. `at` outside
    /// `1..=page_count() + 1` is `edit.argument`. One [`Document::batch`]: `add` writes the page
    /// dictionaries (their `/Parent` is [`InsertPlace::node`]) and returns their numbers in order;
    /// then `/Kids` and `/Count` of the nodes on the path are written. An empty list writes no node.
    /// An error of `add` rolls the whole call back.
    pub fn insert_with(
        &mut self,
        at: usize,
        add: impl FnOnce(&mut Batch<'_>, &InsertPlace) -> Result<Vec<ObjId>, Error>,
    ) -> Result<Vec<ObjId>, Error> {
        let count = self.page_count();
        if at == 0 || at > count + 1 {
            return Err(argument(format!(
                "insertion place {at} is outside 1..={}",
                count + 1
            )));
        }
        let plan = plan_insert(self, at)?;
        let (crop, rotate) = plan.gives();
        let place = InsertPlace {
            node: plan.node(),
            crop,
            rotate,
        };
        self.batch(|batch| {
            let ids = add(batch, &place)?;
            if !ids.is_empty() {
                write_nodes(batch, plan, &ids)?;
            }
            Ok(ids)
        })
    }
}
