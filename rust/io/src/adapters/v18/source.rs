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

//! The source of a V18 build: its metadata, its samples and its sensors.
//!
//! **The metadata and the samples are the toolkit's source** ([`crate::toolkit::source::SampleSource`]), which holds the metadata that the reader built, the locator that knows where the
//! samples are and the two reports. **V18 adds what only it has:** the sensors' records (OPC UA events), answered here from the sensors' columns. The images are archive members, not
//! datasets of the HDF5 file, and are not answered by this source yet.

use std::sync::Arc;

use build_log_model::{
    AvailabilityReport, BuildMeta, BuildOverview, BuildSource, CacheStats, ColumnData,
    ColumnRequest, ColumnSource, Error, EventColumns, EventRequest, LaserKey, LayerDetail, LayerId,
    ReadContext, Revision, ValidationReport,
};
use hdf5::Group;

use super::columns::V18Locator;
use super::event_columns;
use crate::toolkit::meta::Meta;
use crate::toolkit::source::SampleSource;

/// A V18 build: the toolkit's source, with V18's sensors.
pub struct V18Source {
    inner: SampleSource<V18Locator>,
}

impl V18Source {
    /// A source of a build that is already whole.
    pub fn new(build: BuildMeta, mount: Group) -> Self {
        let build = Arc::new(build);
        let locator = V18Locator::new(Arc::clone(&build), mount);
        V18Source {
            inner: SampleSource::new(build, locator),
        }
    }

    /// The source of the build under `mount`, whose metadata is read as it is asked for: **the build's own level and the list of the layers, and no layer.** Faults in either are
    /// reported here.
    pub fn open(mount: &Group) -> Result<Self, Error> {
        let walk = super::walk::V18Walk::open(mount)?;
        let meta = Meta::lazy(Arc::new(walk))?;
        Ok(V18Source::with_meta(meta, mount.clone()))
    }

    /// A source whose metadata is read as it is asked for: the locator shares `meta`.
    pub fn with_meta(meta: Arc<Meta>, mount: Group) -> Self {
        let locator = V18Locator::with_meta(Arc::clone(&meta), mount);
        V18Source {
            inner: SampleSource::with_meta(meta, locator),
        }
    }

    /// The metadata of the source, with what has been read of it.
    pub fn meta(&self) -> &Arc<Meta> {
        self.inner.meta()
    }
}

impl ColumnSource for V18Source {
    fn read(&self, request: &ColumnRequest, context: &ReadContext) -> Result<ColumnData, Error> {
        self.inner.read(request, context)
    }

    fn read_events(
        &self,
        request: &EventRequest,
        context: &ReadContext,
    ) -> Result<EventColumns, Error> {
        event_columns::read_events(&self.inner.columns().locator().mount, request, context)
            .map_err(|error| error.at(request.location()))
    }

    fn cache_stats(&self) -> Option<CacheStats> {
        self.inner.cache_stats()
    }
}

impl BuildSource for V18Source {
    fn build(&self) -> Result<Arc<BuildMeta>, Error> {
        self.inner.build()
    }

    fn revision(&self) -> Result<Revision, Error> {
        self.inner.revision()
    }

    fn layers(&self) -> Result<Vec<LayerId>, Error> {
        self.inner.layers()
    }

    fn lasers_in_layer(&self, layer: LayerId) -> Result<Vec<LaserKey>, Error> {
        self.inner.lasers_in_layer(layer)
    }

    fn overview(&self) -> Result<Arc<BuildOverview>, Error> {
        self.inner.overview()
    }

    fn layer_meta(&self, layer: LayerId) -> Result<Arc<LayerDetail>, Error> {
        self.inner.layer_meta(layer)
    }

    fn validate(&self) -> Result<Arc<ValidationReport>, Error> {
        self.inner.validate()
    }

    fn availability(&self) -> Result<Arc<AvailabilityReport>, Error> {
        self.inner.availability()
    }
}
