use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::ComhairleState;
use crate::bulk_storage_service::FileMetadata;
use crate::error::ComhairleError;
use crate::models::media::{self, CreateMedia, Media, MediaContentType};

#[derive(Serialize, Deserialize, Debug, JsonSchema, Clone)]
pub(super) struct LearnMediaExIm {
    filename: String,
    name: String,
    alt: String,
    content_type: MediaContentType,
    sha256: String,
    /// Base64-encoded file bytes, so import need not contact the source server.
    data: String,
}

fn checksum(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

async fn find_media(db: &sqlx::PgPool, source: &str) -> Result<Option<Media>, ComhairleError> {
    let Some((store, key)) = Media::storage_location(source) else {
        return Ok(None);
    };
    media::find_by_storage_key(db, &store, &key).await
}

impl LearnMediaExIm {
    pub(super) async fn export(
        state: &ComhairleState,
        source: &str,
    ) -> Result<Option<Self>, ComhairleError> {
        let Some(media) = find_media(&state.db, source).await? else {
            if let Some((store, _)) = Media::storage_location(source)
                && state
                    .config
                    .bulk_storage_service
                    .as_ref()
                    .is_some_and(|config| config.store_name == store)
            {
                return Err(ComhairleError::ResourceNotFound(format!(
                    "Media referenced by Learn page: {source}"
                )));
            }
            return Ok(None);
        };
        let storage = state.required_bulk_storage_service()?;
        let store = storage_name(state)?;
        if media.store_name != store {
            return Err(ComhairleError::CorruptedData(format!(
                "Learn media {} is not in the configured media store",
                media.id
            )));
        }

        let data = storage.get_file(&media.storage_key).await?;
        Ok(Some(Self {
            filename: media.filename,
            name: media.name,
            alt: media.alt,
            content_type: media.content_type,
            sha256: checksum(&data),
            data: STANDARD.encode(data),
        }))
    }

    pub(super) fn validate(&self) -> Result<Vec<u8>, ComhairleError> {
        let data = STANDARD.decode(&self.data).map_err(|error| {
            ComhairleError::BadRequest(format!(
                "Invalid base64 for Learn media {}: {error}",
                self.filename
            ))
        })?;
        if checksum(&data) != self.sha256 {
            return Err(ComhairleError::BadRequest(format!(
                "Checksum mismatch for Learn media {}",
                self.filename
            )));
        }
        i32::try_from(data.len()).map_err(|_| {
            ComhairleError::BadRequest(format!("Learn media {} is too large", self.filename))
        })?;
        Ok(data)
    }

    pub(super) async fn import(
        &self,
        state: &ComhairleState,
        owner_id: &Uuid,
        transaction: &mut sqlx::PgConnection,
        can_upload: bool,
        uploaded: &mut Vec<String>,
    ) -> Result<String, ComhairleError> {
        let data = self.validate()?;
        let size = i32::try_from(data.len()).map_err(|_| {
            ComhairleError::BadRequest(format!("Learn media {} is too large", self.filename))
        })?;

        let storage = state.required_bulk_storage_service()?;
        let store = storage_name(state)?;
        // Client-supplied sizes may be stale, so only filter by type before hashing.
        for candidate in
            media::list_checksum_candidates(&mut *transaction, store, &self.content_type).await?
        {
            match storage.get_file(&candidate.storage_key).await {
                Ok(bytes) if checksum(&bytes) == self.sha256 => return Ok(candidate.url()),
                Ok(_) => {}
                Err(error) => return Err(error.into()),
            }
        }

        if !can_upload {
            return Err(ComhairleError::UserNotAuthorized);
        }
        let mut storage_key = format!("imported-media/{}", Uuid::new_v4());
        // Legacy video embeds use the URL extension to recognise playable files.
        if let Some(extension) = Path::new(&self.filename)
            .extension()
            .and_then(|extension| extension.to_str())
            .filter(|extension| {
                !extension.is_empty()
                    && extension.len() <= 16
                    && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
        {
            storage_key.push('.');
            storage_key.push_str(extension);
        }
        // Record the key before upload: even a failed request may have written it.
        uploaded.push(storage_key.clone());
        storage
            .upload_file(
                &storage_key,
                data,
                FileMetadata::new(self.content_type.to_string(), true),
            )
            .await?;
        let media = media::create(
            &mut *transaction,
            &CreateMedia {
                store_name: store.to_owned(),
                storage_key,
                filename: self.filename.clone(),
                name: self.name.clone(),
                alt: self.alt.clone(),
                size,
                content_type: self.content_type.clone(),
            },
            owner_id,
        )
        .await?;
        Ok(media.url())
    }
}

fn storage_name(state: &ComhairleState) -> Result<&str, ComhairleError> {
    state
        .config
        .bulk_storage_service
        .as_ref()
        .map(|config| config.store_name.as_str())
        .ok_or(ComhairleError::NoBulkStorageServiceConfigured)
}
