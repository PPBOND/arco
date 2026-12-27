use super::*;
enum ReviewStatus {
    Unchanged,
    Changed { replaced: bool },
}
impl Repository {
    pub(crate) async fn review(self, raw: &str, old: Option<&str>) -> Result<GitReviewResult> {
        self.review_at(raw, old, None, None).await
    }

    pub(crate) async fn review_since(
        self,
        raw: &str,
        old: Option<&str>,
        known: Option<&str>,
    ) -> Result<GitReviewResult> {
        self.review_at(raw, old, None, known).await
    }

    pub(super) async fn review_at(
        self,
        raw: &str,
        old: Option<&str>,
        head: Option<gix::ObjectId>,
        known: Option<&str>,
    ) -> Result<GitReviewResult> {
        let (path, absolute) = checked_path(self.root(), raw)?;
        let old = old
            .map(|raw| checked_path(self.root(), raw).map(|(path, _)| path))
            .transpose()?;
        let target = path.clone();
        let source = old.clone();
        let (base, output, untracked) = self
            .read(move |repo| super::super::native::patch(repo, head, &target, source.as_deref()))
            .await?;
        let snapshot = fingerprint(&[
            base.as_bytes(),
            path.as_bytes(),
            old.as_deref().unwrap_or_default().as_bytes(),
            &output.data,
            &[u8::from(output.truncated)],
        ]);
        let renamed = old.is_some();
        let mut result = GitReviewResult {
            old_path: Some(old.unwrap_or_else(|| path.clone())),
            path,
            snapshot,
            rows: Vec::new(),
            gaps: Vec::new(),
            binary: false,
            truncated: output.truncated,
            notes: Vec::new(),
        };
        let ReviewStatus::Changed { replaced } =
            Self::parse_review(&mut result, &output, renamed, &absolute, known)
        else {
            return Ok(result);
        };
        if untracked {
            self.include_untracked(&mut result, replaced, renamed)
                .await?;
        }
        if !replaced && !result.binary && result.old_path.is_some() && absolute.is_file() {
            result.gaps = context_gaps(&result.rows, result.truncated);
        }
        if known == Some(result.snapshot.as_str()) {
            result.rows.clear();
            result.gaps.clear();
        }
        Ok(result)
    }

    fn parse_review(
        result: &mut GitReviewResult,
        output: &Capture,
        renamed: bool,
        absolute: &Path,
        known: Option<&str>,
    ) -> ReviewStatus {
        let patch_text = String::from_utf8_lossy(&output.data);
        let patch = if output.truncated && !patch_text.ends_with('\n') {
            patch_text
                .rsplit_once('\n')
                .map_or("", |(complete, _)| complete)
        } else {
            &patch_text
        };
        let replaced = patch
            .lines()
            .take(3)
            .any(|line| line.starts_with("deleted file mode "))
            && absolute.is_file();
        if !renamed
            && patch
                .lines()
                .take(3)
                .any(|line| line.starts_with("new file mode "))
        {
            result.old_path = None;
        }
        let mut lines = 0;
        result.binary = patch.lines().any(|line| {
            lines += 1;
            line.starts_with("Binary files ") || line == "GIT binary patch"
        });
        let unchanged =
            !output.data.is_empty() && !replaced && known == Some(result.snapshot.as_str());
        // On a cache hit only count rows if they could exceed the limit. Headers can be skipped.
        if !result.binary && (!unchanged || (!result.truncated && lines > ROW_LIMIT)) {
            result.rows = patch_rows(patch, &mut result.truncated, !unchanged);
        }
        if unchanged {
            return ReviewStatus::Unchanged;
        }
        ReviewStatus::Changed { replaced }
    }

    async fn include_untracked(
        self,
        result: &mut GitReviewResult,
        replaced: bool,
        renamed: bool,
    ) -> Result<()> {
        let root = self.root;
        let path = result.path.clone();
        let file = tokio::task::spawn_blocking(move || read_file(Some(&root), &path))
            .await
            .map_err(crate::internal)??;
        if !replaced && !renamed {
            result.old_path = None;
        }
        if let (
            FilePreviewContent::Text {
                text, truncated, ..
            },
            Some(review),
        ) = (file.content, file.review)
        {
            result.binary = false;
            result.snapshot =
                fingerprint(&[result.snapshot.as_bytes(), review.snapshot.as_bytes()]);
            let limit = if replaced && !result.rows.is_empty() {
                let keep = ROW_LIMIT - (review.last_line as usize).min(ROW_LIMIT / 2) - 1;
                result.truncated |= result.rows.len() > keep;
                result.rows.truncate(keep);
                let limit = ROW_LIMIT - result.rows.len() - 1;
                result.rows.push(row(
                    Kind::Hunk,
                    &format!("@@ -0,0 +1,{} @@", review.last_line),
                    None,
                    None,
                ));
                limit
            } else {
                ROW_LIMIT
            };
            result.truncated |= truncated || review.last_line as usize > limit;
            result.rows.extend(
                text.lines()
                    .take((review.last_line as usize).min(limit))
                    .enumerate()
                    .map(|(index, line)| row(Kind::Added, line, None, Some(index as u32 + 1))),
            );
        } else {
            result.binary = result.rows.is_empty();
        }
        Ok(())
    }

    pub(crate) async fn review_context(
        self,
        params: &GitReviewContextParams,
        cache: &ContextCache,
    ) -> Result<Vec<GitReviewRow>> {
        if !(1..=100).contains(&params.count) || params.old_line == 0 || params.new_line == 0 {
            return Err(bad_request(
                "Expected 1–100 context lines with positive offsets",
            ));
        }
        let Some(head) = self.read(super::super::native::head_id).await? else {
            return Ok(Vec::new());
        };
        let latest = self.latest_review(params, cache, head).await?;
        let gap = Self::checked_gap(&latest, params)?;
        let Some(old_path) = &latest.old_path else {
            return Ok(Vec::new());
        };
        let old_read = self.context_at_head(cache, head, old_path);
        let root = self.root().to_owned();
        let path = relative_path(&latest.path)?;
        let start = params.new_line;
        let count = params.count;
        let new_read = async {
            tokio::task::spawn_blocking(move || {
                let (file, _, _) = open_preview_file(&root.join(path), Some(&root))?;
                read_context_lines(file, start, count)
            })
            .await
            .map_err(crate::internal)?
        };
        let (old, (new, truncated)) = tokio::try_join!(old_read, new_read)?;
        let Some(old) = old else {
            return Ok(Vec::new());
        };
        let mut rows = Vec::with_capacity(params.count as usize);
        for (offset, (old, new)) in old.lines(params.old_line).zip(&new).enumerate() {
            if old != new {
                return Err(bad_request(
                    "The reviewed context changed. Refresh the diff",
                ));
            }
            let offset = offset as u32;
            rows.push(row(
                Kind::Context,
                new,
                Some(params.old_line + offset),
                Some(params.new_line + offset),
            ));
        }
        if rows.len() < params.count as usize && (gap.count.is_some() || truncated || old.truncated)
        {
            return Err(bad_request(
                "Context is outside the 8 MiB scan limit or no longer matches the file",
            ));
        }
        Ok(rows)
    }

    fn checked_gap<'a>(
        latest: &'a GitReviewResult,
        params: &GitReviewContextParams,
    ) -> Result<&'a GitReviewGap> {
        if latest.snapshot != params.snapshot {
            return Err(bad_request(
                "The reviewed snapshot changed. Refresh the diff",
            ));
        }
        let gap = latest
            .gaps
            .iter()
            .find(|gap| {
                let offset = params.old_line.checked_sub(gap.old_line);
                offset.is_some()
                    && offset == params.new_line.checked_sub(gap.new_line)
                    && offset
                        .and_then(|offset| offset.checked_add(params.count))
                        .is_some_and(|end| gap.count.is_none_or(|count| end <= count))
            })
            .ok_or_else(|| bad_request("The requested rows are outside an unchanged gap"))?;
        Ok(gap)
    }

    async fn latest_review(
        &self,
        params: &GitReviewContextParams,
        cache: &ContextCache,
        head: gix::ObjectId,
    ) -> Result<Arc<GitReviewResult>> {
        let commit = head.to_string();
        let inputs = review_inputs(self.root(), &params.path, params.old_path.as_deref());
        let cached = {
            let cache = cache.review.lock().await;
            cache
                .as_ref()
                .filter(|entry| {
                    entry.root == self.root()
                        && entry.head == commit
                        && entry.requested_path == params.path
                        && entry.requested_old_path == params.old_path
                        && inputs.as_ref() == Some(&entry.inputs)
                })
                .map(|entry| entry.result.clone())
        };
        let latest = if let Some(result) = cached {
            result
        } else {
            let mut result = self
                .clone()
                .review_at(&params.path, params.old_path.as_deref(), Some(head), None)
                .await?;
            result.rows = Vec::new();
            let result = Arc::new(result);
            if let Some(inputs) = inputs
                && review_inputs(self.root(), &params.path, params.old_path.as_deref()).as_ref()
                    == Some(&inputs)
            {
                *cache.review.lock().await = Some(CachedReview {
                    root: self.root().to_owned(),
                    head: commit,
                    requested_path: params.path.clone(),
                    requested_old_path: params.old_path.clone(),
                    inputs,
                    result: result.clone(),
                });
            }
            result
        };
        Ok(latest)
    }

    async fn context_at_head(
        &self,
        cache: &ContextCache,
        head: gix::ObjectId,
        old_path: &str,
    ) -> Result<Option<Arc<ContextText>>> {
        let spec = format!("{head}:{old_path}");
        let mut cached = cache.old.lock().await;
        if let Some(entry) = cached
            .as_ref()
            .filter(|entry| entry.root == self.root() && entry.object == spec)
        {
            return Ok(Some(entry.file.clone()));
        }
        let path = old_path.to_owned();
        let Some(capture) = self
            .read(move |repo| super::super::native::original(repo, head, &path, CONTEXT_SCAN_LIMIT))
            .await?
            .filter(|capture| !capture.binary)
        else {
            return Ok(None);
        };
        let file = Arc::new(ContextText::new(capture)?);
        *cached = Some(OldContext {
            root: self.root().to_owned(),
            object: spec,
            file: file.clone(),
        });
        Ok(file.into())
    }
}
