use super::*;

impl RpcCall<'_> {
    pub(super) async fn usage(self) -> Result<Output> {
        match self.method {
            "usage.summary" => output(self.state.core.usage_summary(parse(self.params)?).await?),
            _ => unknown(self.method),
        }
    }
}
