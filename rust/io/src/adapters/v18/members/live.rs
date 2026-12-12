// Copyright (c) 2026 Trusted Metal. All Rights Reserved.
//
// This source code is licensed under a proprietary Consortium Shared-Source License.
//
// RESTRICTED ACCESS: Use, modification, and redistribution of this code are strictly
// limited to active corporate members of America Makes in good standing.
// Redistribution to the general public or non-members is strictly prohibited.
// Redistribution of any Generated Artifacts or outputs outside your organization is forbidden.
//
// See the accompanying LICENSE file for the full terms of this agreement.

//! Following a growing archive of per-layer members while its writer appends to it (`docs/layouts/v18-members.md`, section 8).
//!
//! * **What a reader sees is what is committed.** The walk reads the local headers that are new since the last refresh. A layer becomes visible when its **layer record** is whole,
//!   its bytes match the CRC-32 of its local header, it parses, and every member it lists was walked before it with the size it lists; the end of the build likewise when
//!   `build/end.json` is. Members after the last such point are not used, and are walked again at the next refresh: on any system a header or a record that was read while it was
//!   being written is read again, and is never taken for damage.
//! * **Nothing is believed of the file but its local headers.** A member's place is where its local header is; an offset in a layer record is a hint that is not used.
//! * **The end.** Once the walk meets the central directory the writer has finished: every member is final, and the source loads the build as a finished file is loaded (from
//!   its index), so its sensor queries use the consolidated member. Members appended later (images) are not followed: open the file again for them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use build_log_archive::{LiveFile, Member, ReadAt, Tail, Walker};
use build_log_model::{Error, ErrorKind, LayerId};

use super::super::layout::{self, AttachmentRecord, BuildJson, ChunkEntry, EndJson, LayerRecord};
use super::contents::{read_json, Contents, FileBytes, Find};
use super::pq::corrupt;
use super::source::{MembersSource, Snapshot};
use crate::digest::LayerCheck;
use crate::live::{Attachment, LiveSource, Refresh};

/// What a source that follows a growing file keeps between refreshes: the members it has committed, in the order of the file.
pub(crate) struct Follow {
    members: Vec<Member>,
    names: HashMap<String, usize>,
    finished: bool,
}

/// The members a walk can name: the committed ones, and the new ones before the member being looked at.
struct Walked<'a> {
    follow: &'a Follow,
    fresh: &'a [Member],
}

impl Find for Walked<'_> {
    fn find(&self, name: &str) -> Option<&Member> {
        match self.follow.names.get(name) {
            Some(&i) => Some(&self.follow.members[i]),
            None => self.fresh.iter().find(|m| m.name == name),
        }
    }
}

/// What one walk found.
struct Step {
    /// The new members, of which the first `committed` are committed.
    fresh: Vec<Member>,
    committed: usize,
    /// The contents with what was committed, if anything was.
    contents: Option<Contents>,
    added: Vec<LayerId>,
    attachments_added: Vec<String>,
    finished: bool,
    stalled: Option<String>,
}

/// The first member that a list names and the walk has not found whole with the size listed, if any.
fn missing<'e>(
    entries: impl IntoIterator<Item = (&'e str, u64)>,
    walked: &dyn Find,
) -> Option<String> {
    entries
        .into_iter()
        .find_map(|(name, size)| match walked.find(name) {
            Some(m) if m.size == size => None,
            Some(m) => Some(format!(
                "`{name}` is listed with {size} bytes and its local header says {}",
                m.size
            )),
            None => Some(format!(
                "`{name}` is listed and has not been found before it"
            )),
        })
}

fn chunk_entries(chunks: &[ChunkEntry]) -> impl Iterator<Item = (&str, u64)> {
    chunks.iter().map(|c| (c.member.as_str(), c.size))
}

impl Follow {
    fn position(&self) -> u64 {
        self.members.last().map_or(0, Member::data_end)
    }

    fn commit(&mut self, members: impl IntoIterator<Item = Member>) {
        for m in members {
            self.names.insert(m.name.clone(), self.members.len());
            self.members.push(m);
        }
    }

    /// Walks what is new and commits what can be: layer records and the end, checked as the module says.
    fn step(&self, bytes: &dyn ReadAt, base: &Contents) -> Result<Step, Error> {
        let mut walker = Walker::at(self.position());
        let mut stalled = None;
        if let Err(e) = walker.advance(bytes) {
            // a header read while it was being written can look damaged: it is read again next time
            match e.kind() {
                ErrorKind::Corrupt { .. } => stalled = Some(e.to_string()),
                _ => return Err(e),
            }
        }
        if walker.tail() == Some(Tail::Unknown) {
            stalled = Some(format!(
                "the bytes at {} are not a member's local header (yet)",
                walker.position()
            ));
        }
        let fresh = walker.members().to_vec();
        let mut step = Step {
            fresh: Vec::new(),
            committed: 0,
            contents: None,
            added: Vec::new(),
            attachments_added: Vec::new(),
            finished: false,
            stalled: None,
        };
        let not_yet = |m: &Member| {
            format!(
                "`{}` does not match its CRC-32 (yet): it is read again at the next refresh",
                m.name
            )
        };
        for (i, m) in fresh.iter().enumerate() {
            let earlier = Walked {
                follow: self,
                fresh: &fresh[..i],
            };
            if let Some(layer) = layout::layer_of_record(&m.name) {
                let Some(record) = read_json::<LayerRecord>(bytes, m)? else {
                    stalled = Some(not_yet(m));
                    break;
                };
                if record.layer != layer {
                    return Err(corrupt(format!(
                        "`{}` holds the record of layer {}",
                        m.name, record.layer
                    )));
                }
                let lasers = record.lasers.iter().map(|e| (e.member.as_str(), e.size));
                if let Some(why) =
                    missing(lasers.chain(chunk_entries(&record.sensor_chunks)), &earlier)
                {
                    stalled = Some(why);
                    break;
                }
                step.contents
                    .get_or_insert_with(|| base.clone())
                    .add_record(record, &earlier)?;
                step.added.push(LayerId(layer));
                step.committed = i + 1;
            } else if layout::batch_of_attachment_record(&m.name).is_some() {
                let Some(record) = read_json::<AttachmentRecord>(bytes, m)? else {
                    stalled = Some(not_yet(m));
                    break;
                };
                let listed = record.members.iter().map(|e| (e.member.as_str(), e.size));
                if let Some(why) = missing(listed, &earlier) {
                    stalled = Some(why);
                    break;
                }
                step.attachments_added
                    .extend(record.members.iter().map(|e| e.member.clone()));
                step.contents
                    .get_or_insert_with(|| base.clone())
                    .add_attachment_record(record, &earlier)?;
                step.committed = i + 1;
            } else if m.name == layout::END_MEMBER {
                let Some(end) = read_json::<EndJson>(bytes, m)? else {
                    stalled = Some(not_yet(m));
                    break;
                };
                if let Some(why) = missing(chunk_entries(&end.sensor_chunks), &earlier) {
                    stalled = Some(why);
                    break;
                }
                step.contents
                    .get_or_insert_with(|| base.clone())
                    .add_end(end, &earlier)?;
                step.committed = i + 1;
            }
        }
        if stalled.is_none() && walker.tail() == Some(Tail::Finished) {
            // the writer wrote its central directory after every member: they are all final
            let all: Vec<Member> = self.members.iter().chain(&fresh).cloned().collect();
            let contents = Contents::of_finished(bytes, &all, Some(layout::INDEX_MEMBER))?;
            step.added = contents
                .layers
                .difference(&base.layers)
                .map(|&l| LayerId(l))
                .collect();
            step.attachments_added = contents
                .attachments
                .keys()
                .filter(|n| !base.attachments.contains_key(*n))
                .cloned()
                .collect();
            step.contents = Some(contents);
            step.committed = fresh.len();
            step.finished = true;
        }
        step.fresh = fresh;
        step.stalled = stalled;
        Ok(step)
    }
}

impl MembersSource {
    /// Follows the build in a growing `file`: walks it from the start, reads its build level (which its writer writes when it creates the file), and commits every layer that is
    /// complete. `NotPresent` if the build level is not there yet.
    pub fn follow(file: Arc<LiveFile>) -> Result<Self, Error> {
        let mut walker = Walker::new();
        walker.advance(file.as_ref())?;
        let Some(at) = walker
            .members()
            .iter()
            .position(|m| m.name == layout::BUILD_MEMBER)
        else {
            return Err(Error::new(ErrorKind::NotPresent {
                what: format!(
                    "`{}` (its writer writes it when it creates the file): follow it again in a moment",
                    layout::BUILD_MEMBER
                ),
            }));
        };
        let start = &walker.members()[..=at];
        let build: BuildJson = read_json(file.as_ref(), &start[at])?.ok_or_else(|| {
            Error::new(ErrorKind::NotPresent {
                what: format!(
                    "`{}` as it was written (its bytes do not match its CRC-32 yet)",
                    layout::BUILD_MEMBER
                ),
            })
        })?;
        let mut follow = Follow {
            members: Vec::new(),
            names: HashMap::new(),
            finished: false,
        };
        follow.commit(start.iter().cloned());
        let bytes: FileBytes = file;
        let state = Snapshot::new(
            Contents::started(build),
            Default::default(),
            Arc::clone(&bytes),
        )?;
        let source = MembersSource {
            bytes,
            state: RwLock::new(state),
            follow: Some(Mutex::new(follow)),
            cache: crate::columns::Cache::new(),
        };
        source.refresh()?;
        Ok(source)
    }

    /// Reads what the file holds now that was not there at the last refresh, and makes the complete layers in it visible. A finished file does not change.
    pub fn refresh(&self) -> Result<Refresh, Error> {
        let state = self.state();
        let unchanged = |finished: bool, stalled: Option<String>| Refresh {
            revision: state.revision,
            layers_added: Vec::new(),
            attachments_added: Vec::new(),
            ended: state.contents.end.is_some(),
            finished,
            stalled,
        };
        let Some(follow) = &self.follow else {
            return Ok(unchanged(true, None));
        };
        let mut follow = follow.lock().unwrap_or_else(|e| e.into_inner());
        self.check_file()?;
        if follow.finished {
            return Ok(unchanged(true, None));
        }
        let mut step = follow.step(self.bytes.as_ref(), &state.contents)?;
        let committed: Vec<Member> = step.fresh.drain(..step.committed).collect();
        follow.commit(committed);
        follow.finished = step.finished;
        let Some(contents) = step.contents else {
            return Ok(unchanged(false, step.stalled));
        };
        let next = Snapshot::new(contents, state.revision.next(), Arc::clone(&self.bytes))?;
        let refresh = Refresh {
            revision: next.revision,
            layers_added: step.added,
            attachments_added: step.attachments_added,
            ended: next.contents.end.is_some(),
            finished: step.finished,
            stalled: step.stalled,
        };
        *self.state.write().unwrap_or_else(|e| e.into_inner()) = next;
        Ok(refresh)
    }
}

impl LiveSource for MembersSource {
    fn refresh(&self) -> Result<Refresh, Error> {
        MembersSource::refresh(self)
    }

    fn verify_layer(&self, layer: LayerId) -> Result<LayerCheck, Error> {
        MembersSource::verify_layer(self, layer)
    }

    fn attachments(&self) -> Result<Vec<Attachment>, Error> {
        Ok(MembersSource::attachments(self))
    }

    fn read_attachment(&self, name: &str) -> Result<Vec<u8>, Error> {
        MembersSource::read_attachment(self, name)
    }
}
