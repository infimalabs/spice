//! Saved Drafts rebase their description and artifacts independently.

use super::{ComposerDraft, DraftImage, DraftStore, Media};

impl ComposerDraft {
    fn replace_images(&mut self, attachments: Vec<DraftImage>) {
        for quote in &mut self.quotes {
            quote.attachments.clear();
        }
        self.attachments = attachments;
    }
}

impl DraftStore {
    /// Adopt the sent text without rolling back a separately refreshed image baseline.
    pub(crate) fn saved(&mut self, target: String, mut saved: ComposerDraft, images_saved: bool) {
        if !images_saved
            && let Some(drawn) = self.2.get(&target)
            && !saved.media().eq(drawn.media())
        {
            saved.replace_images(drawn.images().cloned().collect());
        }
        self.2.insert(target, saved);
    }

    pub(crate) fn drawn_body(&self, target: &str) -> Option<&str> {
        self.2.get(target).map(|drawn| drawn.body.as_str())
    }

    /// Record the description basis independently of the local text and images.
    pub(crate) fn rebase_body(&mut self, target: String, body: String, keep_local: bool) {
        if keep_local {
            self.2.entry(target).or_default().body = body;
        } else {
            self.2.entry(target.clone()).or_default();
            self.set_body(target, body);
        }
    }

    /// Draw the saved context unless the operator already holds a composition.
    pub(crate) fn hydrate(&mut self, target: String, body: String, media: Vec<Media>) {
        if self.0.contains_key(&target) {
            return;
        }
        let drawn = ComposerDraft {
            body,
            attachments: self.new_images(media),
            ..ComposerDraft::default()
        };
        self.2.insert(target.clone(), drawn.clone());
        self.0.insert(target, drawn);
    }

    /// Keep the new Draft's still-unpublished attachments as local changes.
    pub(crate) fn seed_draft(&mut self, target: String, body: String, media: Vec<Media>) {
        self.hydrate(target.clone(), body, Vec::new());
        let images = self.new_images(media);
        self.draft_mut(target).replace_images(images);
    }

    fn new_images(&mut self, media: impl IntoIterator<Item = Media>) -> Vec<DraftImage> {
        media
            .into_iter()
            .map(|media| DraftImage::new(self.issue_image(), media))
            .collect()
    }

    fn image_basis(&self, target: &str) -> Option<&[String]> {
        self.3.get(target).map(Vec::as_slice)
    }

    fn images_edited(&self, target: &str) -> bool {
        !self
            .0
            .get(target)
            .into_iter()
            .flat_map(ComposerDraft::media)
            .eq(self
                .2
                .get(target)
                .into_iter()
                .flat_map(ComposerDraft::media))
    }

    /// Only authored media needs a replacement, and only while its basis is
    /// the complete image set admitted by the resident.
    pub(crate) fn image_edit_basis<'a>(
        &self,
        target: &str,
        admitted: Option<&'a [String]>,
    ) -> Result<Option<&'a [String]>, &'static str> {
        if !self.images_edited(target) {
            return Ok(None);
        }
        let admitted =
            admitted.ok_or("The complete saved image set is unavailable for editing.")?;
        if self.image_basis(target) != Some(admitted) {
            return Err(
                "Saved images changed in another editor. Use the saved images before saving or filing.",
            );
        }
        Ok(Some(admitted))
    }

    /// Advance only the media baseline. An overlapping remote edit keeps the
    /// previous witness and the operator's changes until they choose to discard.
    pub(crate) fn refresh_images(
        &mut self,
        target: String,
        basis: Option<&[String]>,
        media: &[Media],
        discard: bool,
    ) {
        if !discard && basis.is_some() && basis == self.image_basis(&target) {
            return;
        }
        let matches = |draft: Option<&ComposerDraft>| {
            draft.into_iter().flat_map(ComposerDraft::media).eq(media)
        };
        if discard || !matches(self.2.get(&target)) {
            let drawn = if matches(self.0.get(&target)) {
                self.0
                    .get(&target)
                    .into_iter()
                    .flat_map(ComposerDraft::images)
                    .cloned()
                    .collect()
            } else {
                if !discard && self.images_edited(&target) {
                    return;
                }
                let drawn = self.new_images(media.iter().cloned());
                self.draft_mut(target.clone()).replace_images(drawn.clone());
                drawn
            };
            self.2
                .entry(target.clone())
                .or_default()
                .replace_images(drawn);
        }
        if let Some(basis) = basis {
            self.3.insert(target, basis.to_vec());
        } else {
            self.3.remove(&target);
        }
    }
}
