# Provenance, quality and extras

This page covers three kinds of side information that travel with the metadata: **origins** (how a value came to be, when it was not simply read from the file), the **provenance** and **quality** records a file states about the build, and the **extra** passthrough that keeps everything the adapter did not type, so nothing a file holds is dropped. All items are in `build-log-model` and re-exported at the root of `build_log`. See [Identity, metadata and context](identity-meta-context.md) for the meaning of the "constructed by" markers.

## Contents

- [Module `provenance`](#module-provenance): [`Origins`](#origins), [`Origin`](#origin), [`NotReadCause`](#notreadcause), [`Provenance`](#provenance), [`JoinStatus`](#joinstatus)
- [Module `quality`](#module-quality): [`QualityRecord`](#qualityrecord), [`Outcome`](#outcome)
- [Module `extra`](#module-extra): [`Extra`](#extra), [`ExtraAttribute`](#extraattribute), [`AttrValue`](#attrvalue), [`StoredAs`](#storedas), [`StoredClass`](#storedclass), [`AttrShape`](#attrshape), [`TextPadding`](#textpadding), [`TextCharset`](#textcharset), [`UnknownNode`](#unknownnode), [`NodeKind`](#nodekind), [`Dims`](#dims), [`MAX_ATTRIBUTE_BYTES` and `MAX_DIMS`](#max_attribute_bytes-and-max_dims)

---

## Module `provenance`

Source: [provenance.rs](../../../../rust/model/src/provenance.rs)

Where a value came from, and what was done to the data after capture. The rules:

- **Most values come from the file, and say nothing.** Origins are a side table that holds only the values that did not come plainly from the file. It is empty for a file read as it is.
- **An origin never changes a value.** It says how the value came to be, so that a consumer, a conversion or a conformance check can see which values were declared, guessed or filled in.

### `Origins`

```rust
#[non_exhaustive]
pub struct Origins { /* private: BTreeMap<String, Origin> */ }
```

The origins of the values of one node (a build, a layer, a laser, a laser in a layer, a parameter snapshot, an event part), by field name. Only values that did not come plainly from the file are in it.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new() -> Self` | An empty table (same as `Default`). |
| `record` | `fn record(&mut self, field: impl Into<String>, origin: Origin) -> Option<Origin>` | Records how a field came to be; returns the origin it replaced. Adapters set origins only through this. |
| `get` | `fn get(&self, field: &str) -> Option<&Origin>` | The origin of a field, or `None` when it came plainly from the file. |
| `is_empty` | `fn is_empty(&self) -> bool` | Whether nothing is recorded. |
| `iter` | `fn iter(&self) -> impl Iterator<Item = (&str, &Origin)>` | The fields in name order. |

Field names used by the library include `actual_thickness`, `commanded_thickness` and `layer` on a layer, `context.<name>` on a build (see [`BuildContext::origin_name`](identity-meta-context.md#buildcontext)), and per-channel origins on a laser in a layer. Read a channel's origin with [`LaserLayerMeta::channel_origin`](identity-meta-context.md#laserlayermeta) rather than building its key.

**Constructed by:** library. `non_exhaustive`.

```rust
let layer = build.layers.get(LayerId(1)).unwrap();
if let Some(Origin::PlaceholderDropped { raw }) = layer.origins.get("actual_thickness") {
    println!("the file wrote {raw} as a placeholder thickness");
}
```

### `Origin`

```rust
#[non_exhaustive]
pub enum Origin {
    Defaulted,
    Overridden,
    CallerSupplied,
    Inferred,
    Reinterpreted,
    DeclaredByAdapter,
    PlaceholderDropped { raw: String },
    LongestChannel,
    NotRead { cause: NotReadCause, reason: String },
    NullDataspace,
    Other(String),
}
impl Origin {
    pub fn not_read(error: &Error) -> Origin;
}
```

How a value came to be what it is, when that is not simply "the file said so".

| Variant | Meaning |
|---|---|
| `Defaulted` | Not in the file; the library used its default. |
| `Overridden` | The file had a value and the caller replaced it. |
| `CallerSupplied` | Supplied by the caller, for instance from a machine configuration the application loaded (the library never loads one). |
| `Inferred` | A reasoned guess, not a fact of the file (for example a layer built from its lasers). |
| `Reinterpreted` | The file stored the value in a form that had to be read another way, such as a number held as raw bytes in a text attribute. |
| `DeclaredByAdapter` | The adapter supplied it from the documented conventions of the version, such as the stored unit of a raw channel. |
| `PlaceholderDropped { raw }` | The file held a value its writer uses when it does not know (a thickness of `0.0`), read as "not recorded". `raw` is that value as spelled. |
| `LongestChannel` | The sample count is that of the **longest** channel, because the channels of a stream differ in length and the file states no length for the stream. Nothing is cut or padded; each channel keeps its own count. |
| `NotRead { cause, reason }` | Something the file holds was **not read**: a dataset that is not what the version says, a value of an unknown type, a group that cannot be described. The item is left out or described as not recorded, and the build still opens. `reason` is text for a person. |
| `NullDataspace` | The channel holds no value because its dataset has a null dataspace (a type, no data and no dimensions). Recorded and empty, and told apart from a length of zero. |
| `Other(text)` | Another way, by name. |

`not_read(error)` makes a `NotRead` from an error: the cause is `Unsupported` when the error kind is `UnsupportedInVersion`, and `Fault` for any other; the reason is the error's text. The validation and availability reports decide by the cause, not by reading the sentence.

An open domain, `non_exhaustive`.

### `NotReadCause`

Why something was not read: whose fact it is. `Copy`, ordered. `non_exhaustive`.

| Variant | Meaning |
|---|---|
| `Fault` | The file is at fault: what it holds is not what its version says. |
| `Unsupported` | The version or the library does not read this kind of thing (yet). A fact about the library, not the file. |

### `Provenance`

```rust
#[non_exhaustive]
pub struct Provenance {
    pub opcua_join_status: Option<JoinStatus>,
    pub opcua_join_version: Option<String>,
}
impl Provenance {
    pub fn new() -> Self;
}
```

What was done to a build's data after capture, as its file says. Only the post-capture join of OPC UA events to layers is here.

| Field | Meaning |
|---|---|
| `opcua_join_status` | The status of the join ([`JoinStatus`](#joinstatus)). |
| `opcua_join_version` | The version of the join, as written (a text such as `2`, not read as a number). |

A file that records no join has `None` in both, which is not the same as a join that did not complete. `new()` (same as `Default`) says nothing. **Constructed by:** library. `non_exhaustive`.

### `JoinStatus`

How far the OPC UA join got, as the file says. Nothing is worked out from the events. An open domain, `non_exhaustive`.

| Variant | Meaning |
|---|---|
| `Complete` | The join ran to its end. |
| `Other(text)` | A status this library has no name for, exactly as spelled. |

---

## Module `quality`

Source: [quality.rs](../../../../rust/model/src/quality.rs)

Outcomes and the quality record. Only the build's outcome is here. A laser's `complete` flag is a fact of one laser in one layer, so it is on [`LaserLayerMeta`](identity-meta-context.md#laserlayermeta).

### `QualityRecord`

```rust
#[non_exhaustive]
pub struct QualityRecord {
    pub outcome: Outcome,
}
impl QualityRecord {
    pub fn new() -> Self;
}
```

What a build's file says about how the capture went. `new()` (same as `Default`) has the outcome `NotRecorded`. **Constructed by:** library. `non_exhaustive`.

### `Outcome`

How a build ended, as its file says. **It is never worked out**: a file with no status is `NotRecorded`, not complete and not failed. `Default` is `NotRecorded`. An open domain, `non_exhaustive`.

| Variant | Meaning |
|---|---|
| `NotRecorded` | The file says nothing about how the build ended. |
| `Complete` | The writer marked the build finished. |
| `InProgress` | The writer had not marked the build finished when the file was last written: still running, or stopped without being marked. The file does not say which, and neither does this. |
| `Other(text)` | A status this library has no name for, exactly as spelled. |

```rust
match &build.quality.outcome {
    Outcome::Complete => println!("finished"),
    Outcome::InProgress => println!("not marked finished"),
    Outcome::NotRecorded => println!("no status in the file"),
    other => println!("status: {other:?}"),
}
```

---

## Module `extra`

Source: [extra.rs](../../../../rust/model/src/extra.rs)

The passthrough of everything an adapter did not type. The rules:

- **Nothing a file holds is dropped.** An adapter types what the model has a field for and puts everything else here: an attribute with its name, value and **how it was stored** (width, signedness, shape, text form), and a group or dataset by its path, kind, extents and element type.
- **It holds descriptions and small values, never samples.** A dataset is described, never read. An attribute larger than `MAX_ATTRIBUTE_BYTES` is refused, and so is a shape of more than `MAX_DIMS` extents.
- **It says what was stored, not what was meant**, so that the adapter of the version can give the value back as it was.
- **A value that could not be read in full says so** in `ExtraAttribute::issue`; the value is what could be read.

```mermaid
flowchart TD
    E["Extra"] --> A["attributes: name to ExtraAttribute"]
    E --> N["nodes: path to UnknownNode"]
    A --> V["value: AttrValue"]
    A --> S["stored_as: StoredAs"]
    N --> D["dims: Dims"]
    N --> EL["element: StoredAs"]
    N --> NA["its own attributes"]
```

### `Extra`

```rust
#[non_exhaustive]
pub struct Extra { /* private: attributes by name, nodes by path */ }
```

What a node of the build (the build, a layer, a laser, a laser in a layer, a parameter snapshot) holds that the adapter did not type: unknown attributes and unmapped nodes. Empty for a node typed completely.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new() -> Self` | Empty (same as `Default`). |
| `is_empty` | `fn is_empty(&self) -> bool` | Nothing is kept. |
| `len` | `fn len(&self) -> usize` | How many attributes and nodes (a node's own attributes are not counted). |
| `set_attribute` | `fn set_attribute(&mut self, name: impl Into<String>, attribute: ExtraAttribute) -> Result<Option<ExtraAttribute>, Error>` | Keeps an attribute; returns the one it replaced. |
| `attribute` | `fn attribute(&self, name: &str) -> Option<&ExtraAttribute>` | One attribute by name. |
| `attributes` | `fn attributes(&self) -> impl Iterator<Item = (&str, &ExtraAttribute)>` | The attributes, in name order. |
| `attributes_only` | `fn attributes_only(&self) -> Extra` | A copy with the attributes and no nodes (what a build overview keeps). |
| `add_node` | `fn add_node(&mut self, node: UnknownNode) -> Option<UnknownNode>` | Keeps an unmapped node; returns the one at the same path it replaced. |
| `node` | `fn node(&self, path: &[String]) -> Option<&UnknownNode>` | One node by path. |
| `nodes` | `fn nodes(&self) -> impl Iterator<Item = &UnknownNode>` | The nodes, in path order. |

**Errors of `set_attribute`:** `ErrorKind::ValidationError` when the attribute's `value.size_bytes()` exceeds `MAX_ATTRIBUTE_BYTES`.

**Constructed by:** library. `non_exhaustive`.

```rust
for (name, attribute) in build.extra.attributes() {
    println!("{name}: {:?} stored as {:?}", attribute.value, attribute.stored_as.class);
}
for node in build.extra.nodes() {
    println!("{} ({:?}, extents {:?})", node.path.join("/"), node.kind, node.dims.as_slice());
}
```

### `ExtraAttribute`

```rust
#[non_exhaustive]
pub struct ExtraAttribute {
    pub value: AttrValue,
    pub stored_as: StoredAs,
    pub issue: Option<String>,
}
```

One attribute the adapter did not type, as read.

| Field | Meaning |
|---|---|
| `value` | The elements, as read ([`AttrValue`](#attrvalue)). |
| `stored_as` | How it was stored ([`StoredAs`](#storedas)). |
| `issue` | Why the value is not the whole of what the file holds (for example a fixed-length string that could not be read in full); `None` when it is. |

Methods: `new(value: AttrValue, stored_as: StoredAs) -> Self` and the builder `with_issue(self, issue: impl Into<String>) -> Self`. **Constructed by:** library. `non_exhaustive`.

### `AttrValue`

```rust
#[non_exhaustive]
pub enum AttrValue {
    Signed(Vec<i64>),
    Unsigned(Vec<u64>),
    Float(Vec<f64>),
    Text(Vec<String>),
    Bytes(Vec<Vec<u8>>),
}
```

The values of one attribute, the elements in order, in the family the file stored them in. A scalar is one element. Width and signedness are in `StoredAs`.

| Variant | Meaning |
|---|---|
| `Signed` | Integers stored as signed. |
| `Unsigned` | Integers stored as unsigned. |
| `Float` | Floating-point numbers of either width. |
| `Text` | Text that could be read as text. |
| `Bytes` | Raw bytes: a fixed-length string that is not text, kept as read. |

| Method | Signature | Purpose |
|---|---|---|
| `len`, `is_empty` | `fn len(&self) -> usize` | How many elements. |
| `size_bytes` | `fn size_bytes(&self) -> usize` | The size counted against `MAX_ATTRIBUTE_BYTES`: 8 bytes per number, the length for text and raw bytes. |

`non_exhaustive`. A bulk container, bounded by `MAX_ATTRIBUTE_BYTES`.

### `StoredAs`

```rust
#[non_exhaustive]
pub struct StoredAs {
    pub class: StoredClass,
    pub bits: Option<u16>,
    pub signed: Option<bool>,
    pub shape: AttrShape,
    pub fixed_bytes: Option<u64>,
    pub padding: Option<TextPadding>,
    pub charset: Option<TextCharset>,
}
```

How a value was stored, in words that name no file layout. It is what an adapter needs to give the value back as it was.

| Field | Meaning |
|---|---|
| `class` | [`StoredClass`](#storedclass). |
| `bits` | The width of a number, in bits. |
| `signed` | Whether an integer was signed. |
| `shape` | [`AttrShape`](#attrshape). |
| `fixed_bytes` | For fixed-length text, the length in bytes; `None` for variable-length text and numbers. |
| `padding` | [`TextPadding`](#textpadding) of fixed-length text. |
| `charset` | [`TextCharset`](#textcharset) of text. |

| Constructor | Signature | Result |
|---|---|---|
| `new` | `fn new(class: StoredClass) -> Self` | A scalar of this class, nothing else known. |
| `number` | `fn number(class: StoredClass, bits: u16, signed: Option<bool>) -> Self` | An integer or float of this width. |
| `variable_text` | `fn variable_text(charset: Option<TextCharset>) -> Self` | Variable-length text. |
| `fixed_text` | `fn fixed_text(bytes: u64, padding: TextPadding, charset: Option<TextCharset>, class: StoredClass) -> Self` | Fixed-length text (or bytes). |
| `with_shape` | `fn with_shape(self, shape: AttrShape) -> Self` | Builder: sets the shape. |

**Constructed by:** library. `non_exhaustive`.

### `StoredClass`

The class of a stored value: `Integer`, `Float`, `Text`, `Bytes` (raw bytes that are not text), `Other(name)`. An open domain, `non_exhaustive`.

### `AttrShape`

The shape of an attribute. An open domain, `non_exhaustive`.

| Variant | Meaning |
|---|---|
| `Scalar` | One value. |
| `Array { elements }` | One dimension of this many elements. An array of one element is not a scalar; files hold both. |
| `Other(text)` | Another shape, described in words. |

### `TextPadding`

How a fixed-length string is padded, as far as the reader can tell: `NullTerminated`, `NullPadded`, `SpacePadded`, or `Unknown` (the reader could not tell). `Copy`, `non_exhaustive`.

### `TextCharset`

The character set a string was stored in: `Ascii` or `Utf8`. `Copy`, `non_exhaustive`.

### `UnknownNode`

```rust
#[non_exhaustive]
pub struct UnknownNode {
    pub path: Vec<String>,
    pub kind: NodeKind,
    pub dims: Dims,
    pub element: Option<StoredAs>,
    /* private: attributes */
}
```

A group or dataset the adapter did not type, kept by where it is (a path of whole names, below the mount point), what it is, its extents and, for a dataset, its element type. **Its samples are never held**; it keeps its own attributes.

| Method | Signature | Purpose |
|---|---|---|
| `new` | `fn new(path: Vec<String>, kind: NodeKind) -> Self` | A node with no extents, no element type and no attributes. |
| `group` | `fn group(path: Vec<String>) -> Self` | A group. |
| `dataset` | `fn dataset(path: Vec<String>, dims: Dims, element: StoredAs) -> Self` | A dataset with extents and element type. |
| `set_attribute` | `fn set_attribute(&mut self, name: impl Into<String>, attribute: ExtraAttribute) -> Result<Option<ExtraAttribute>, Error>` | Keeps an attribute of the node; `ValidationError` if larger than `MAX_ATTRIBUTE_BYTES`. |
| `attribute` | `fn attribute(&self, name: &str) -> Option<&ExtraAttribute>` | One attribute by name. |
| `attributes` | `fn attributes(&self) -> impl Iterator<Item = (&str, &ExtraAttribute)>` | Its attributes, in name order. |

**Constructed by:** library. `non_exhaustive`.

### `NodeKind`

The kind of an unmapped node: `Group`, `Dataset`, or `Other(name)` (a link, a named datatype). An open domain, `non_exhaustive`.

### `Dims`

```rust
#[non_exhaustive]
pub struct Dims { /* private: Vec<u64> */ }
```

The extents of a dataset, one per dimension. A scalar has none. Also used for the extents of a [`CorrectionGrid`](events-images-grids.md#correctiongrid).

| Method | Signature | Purpose |
|---|---|---|
| `scalar` | `fn scalar() -> Self` | No extents (same as `Default`). |
| `new` | `fn new(extents: &[u64]) -> Result<Self, Error>` | The extents; more than `MAX_DIMS` is `ErrorKind::ValidationError`. |
| `as_slice` | `fn as_slice(&self) -> &[u64]` | The extents. |
| `rank` | `fn rank(&self) -> usize` | How many dimensions. |

**Constructed by:** library. `non_exhaustive`. A bulk container bounded by `MAX_DIMS`; it never holds the dataset's data.

### `MAX_ATTRIBUTE_BYTES` and `MAX_DIMS`

```rust
pub const MAX_ATTRIBUTE_BYTES: usize = 65_536;
pub const MAX_DIMS: usize = 32;
```

`MAX_ATTRIBUTE_BYTES` is the most bytes one kept attribute may hold (see `AttrValue::size_bytes`); anything larger is not metadata, and the adapter reports it and does not keep it. `MAX_DIMS` is the most extents a shape may have.

## See also

- [Identity, metadata and context](identity-meta-context.md)
- [Availability and validation](availability-validation.md)
- [Reading metadata](../../guide/tasks/reading-metadata.md)
