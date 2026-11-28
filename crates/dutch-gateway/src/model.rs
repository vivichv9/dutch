use std::collections::BTreeMap;

use dutch_config::{GatewayConfig, ModelCatalogEntry};

use crate::GatewayError;

/// Catalog of models exposed by the gateway.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelCatalog {
    models: BTreeMap<String, ModelCatalogEntry>,
}

impl ModelCatalog {
    /// Builds a catalog from the gateway configuration.
    ///
    /// # Errors
    ///
    /// Returns [`GatewayError::InvalidConfig`] when a model id is empty or
    /// duplicated.
    pub fn from_config(config: &GatewayConfig) -> Result<Self, GatewayError> {
        let mut models = BTreeMap::new();
        for entry in &config.catalog {
            if entry.id.trim().is_empty() {
                return Err(GatewayError::InvalidConfig {
                    message: "gateway.catalog[].id must not be empty".to_string(),
                });
            }
            if models.insert(entry.id.clone(), entry.clone()).is_some() {
                return Err(GatewayError::InvalidConfig {
                    message: format!("duplicate gateway model id '{}'", entry.id),
                });
            }
        }
        Ok(Self { models })
    }

    /// Returns a model by id.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&ModelCatalogEntry> {
        self.models.get(id)
    }

    /// Returns a model by id or a structured error.
    ///
    /// # Errors
    ///
    /// Returns [`GatewayError::ModelNotFound`] when the id is absent.
    pub fn resolve(&self, id: &str) -> Result<&ModelCatalogEntry, GatewayError> {
        self.models
            .get(id)
            .ok_or_else(|| GatewayError::ModelNotFound {
                model_id: id.to_string(),
            })
    }

    /// All model ids in deterministic order.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.models.keys().map(String::as_str)
    }

    /// All models in deterministic order.
    #[must_use]
    pub fn all(&self) -> Vec<&ModelCatalogEntry> {
        self.models.values().collect()
    }

    /// Number of models.
    #[must_use]
    pub fn len(&self) -> usize {
        self.models.len()
    }

    /// Whether the catalog is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }
}
