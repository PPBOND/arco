use super::*;

impl RpcCall<'_> {
    pub(super) async fn harnesses(self) -> Result<Output> {
        let core = &self.state.core;
        match self.method {
            "harnesses.list" => {
                let params: HarnessesListParams = parse(self.params)?;
                let harnesses = if params.check == Some(true) {
                    core.check_harnesses().await?
                } else {
                    core.harnesses().await
                };
                output(HarnessesResult { harnesses })
            }
            "harnesses.run" => {
                core.run_harness(parse(self.params)?).await?;
                empty()
            }
            "harnesses.cancel" => {
                let params: HarnessIdParams = parse(self.params)?;
                core.cancel_harness(&params.harness).await;
                empty()
            }
            #[cfg(feature = "codex")]
            "harnesses.codex" => {
                let _: Empty = parse(self.params)?;
                output(core.codex_cli_snapshot("codex".into()).await?)
            }
            #[cfg(feature = "codex")]
            "harnesses.codexLatest" => {
                let _: Empty = parse(self.params)?;
                let version = crate::service::codex_cli::latest_version().await?;
                output(CodexLatestResult { version })
            }
            #[cfg(feature = "codex")]
            "harnesses.changeCodex" => {
                let (core, params) = (core.clone(), parse(self.params)?);
                output(finish(async move { core.change_codex_cli(params).await }).await?)
            }
            _ => unknown(self.method),
        }
    }
}
