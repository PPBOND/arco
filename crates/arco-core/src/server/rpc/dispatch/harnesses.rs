use super::*;

impl RpcCall<'_> {
    pub(super) async fn harnesses(self) -> Result<Output> {
        let core = &self.state.core;
        match self.method {
            "harnesses.list" => {
                let params: HarnessesListParams = parse(self.params)?;
                let harnesses = if params.check == Some(true) {
                    self.client.desktop()?;
                    core.check_harnesses().await?
                } else {
                    core.harnesses().await
                };
                output(HarnessesResult { harnesses })
            }
            "harnesses.run" => {
                self.client.desktop()?;
                core.run_harness(parse(self.params)?).await?;
                empty()
            }
            "harnesses.cancel" => {
                self.client.desktop()?;
                let params: HarnessIdParams = parse(self.params)?;
                core.cancel_harness(&params.harness).await;
                empty()
            }
            _ => unknown(self.method),
        }
    }
}
