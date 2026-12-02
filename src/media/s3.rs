use std::time::Duration;

use anyhow::anyhow;
use aws_sdk_s3::presigning::PresigningConfig;
use uuid::Uuid;

use crate::{
    config::Config,
    error::AppError,
    media::{PresignResponse, PRESIGN_EXPIRES_IN_SECS},
};

pub async fn create_presigned_upload(
    s3: &aws_sdk_s3::Client,
    config: &Config,
    user_id: Uuid,
    content_type: &str,
    size_bytes: i64,
    ext: &str,
) -> Result<PresignResponse, AppError> {
    let key = format!("uploads/{user_id}/{}.{ext}", Uuid::new_v4());
    let presigning_config =
        PresigningConfig::expires_in(Duration::from_secs(PRESIGN_EXPIRES_IN_SECS))
            .map_err(|err| AppError::Internal(anyhow!("invalid presigning config: {err}")))?;

    let presigned = s3
        .put_object()
        .bucket(&config.s3_bucket)
        .key(&key)
        .content_type(content_type)
        .content_length(size_bytes)
        .presigned(presigning_config)
        .await
        .map_err(|err| AppError::Internal(anyhow!("failed to generate presigned URL: {err}")))?;

    let upload_url = presigned.uri().to_string();
    let media_url = format!(
        "{}/{}/{}",
        config.s3_endpoint.trim_end_matches('/'),
        config.s3_bucket,
        key
    );

    Ok(PresignResponse {
        upload_url,
        media_url,
        key,
        expires_in_secs: PRESIGN_EXPIRES_IN_SECS,
    })
}
