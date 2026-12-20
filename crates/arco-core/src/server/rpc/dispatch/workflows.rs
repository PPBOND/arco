use super::*;

#[derive(Serialize)]
#[serde(untagged)]
enum Reply {
    Run(WorkflowRunResult),
    Runs(WorkflowRunsResult),
    Templates(WorkflowTemplatesResult),
    Saved(WorkflowTemplateParams),
    Deleted(Empty),
}

impl RpcCall<'_> {
    pub(super) async fn workflows(self) -> Result<Box<RawValue>> {
        let Self {
            state,
            client,
            method,
            params,
            ..
        } = self;
        let core = &state.core;
        if method == "workflows.start" {
            let mut params: WorkflowStartParams = parse(params)?;
            if client.remote() {
                params.cwd = checked_cwd(state, &params.cwd).await?;
            }
            if params.isolate_parallel == Some(true) {
                // Creating worktrees is a desktop workspace action, like workspace.createWorktree.
                client.desktop()?;
            }
            let core = core.clone();
            // Finish creating worktrees and the first sessions even if the client leaves.
            let run = tokio::spawn(async move { core.start_workflow(params).await })
                .await
                .map_err(internal)??;
            return output(WorkflowRunResult { run });
        }
        let remote = client.remote();
        let core = core.clone();
        let method = method.to_owned();
        // Reads and durable state changes can wait on the filesystem.
        let reply = tokio::task::spawn_blocking(move || -> Result<Reply> {
            let value = match method.as_str() {
                "workflows.templates" => Reply::Templates(core.workflow_templates()?),
                "workflows.saveTemplate" => {
                    let params: WorkflowTemplateParams = parse(params)?;
                    let template = core.save_workflow_template(params.template)?;
                    Reply::Saved(WorkflowTemplateParams { template })
                }
                "workflows.deleteTemplate" => {
                    let params: WorkflowTemplateIdParams = parse(params)?;
                    core.delete_workflow_template(&params.template_id)?;
                    Reply::Deleted(Empty::default())
                }
                "workflows.list" => {
                    let params: WorkflowRunsParams = parse(params)?;
                    let roots = if remote { Some(core.projects()?) } else { None };
                    let result = core.workflow_runs(params, roots.as_deref())?;

                    Reply::Runs(result)
                }
                "workflows.get" => {
                    let params: WorkflowRunIdParams = parse(params)?;
                    let run = visible_run(&core, remote, &params.run_id)?;
                    Reply::Run(WorkflowRunResult { run })
                }
                "workflows.decide" => {
                    let params: WorkflowDecideParams = parse(params)?;
                    if remote {
                        visible_run(&core, true, &params.run_id)?;
                    }
                    Reply::Run(WorkflowRunResult {
                        run: core.decide_workflow(params)?,
                    })
                }
                "workflows.setLimit" => {
                    let params: WorkflowSetLimitParams = parse(params)?;
                    if remote {
                        visible_run(&core, true, &params.run_id)?;
                    }
                    Reply::Run(WorkflowRunResult {
                        run: core.set_workflow_limit(params)?,
                    })
                }
                "workflows.resume" | "workflows.stopStep" => {
                    let params: WorkflowStepParams = parse(params)?;
                    if remote {
                        visible_run(&core, true, &params.run_id)?;
                    }
                    let run = if method == "workflows.resume" {
                        core.resume_workflow_step(params)?
                    } else {
                        core.stop_workflow_step(params)?
                    };
                    Reply::Run(WorkflowRunResult { run })
                }
                "workflows.stop" => {
                    let params: WorkflowRunIdParams = parse(params)?;
                    if remote {
                        visible_run(&core, true, &params.run_id)?;
                    }
                    Reply::Run(WorkflowRunResult {
                        run: core.stop_workflow(&params.run_id)?,
                    })
                }
                "workflows.archive" => {
                    let params: WorkflowArchiveParams = parse(params)?;
                    if remote {
                        visible_run(&core, true, &params.run_id)?;
                    }
                    Reply::Run(WorkflowRunResult {
                        run: core.archive_workflow(params)?,
                    })
                }
                _ => return Err(crate::not_found("Unknown workflow method")),
            };
            Ok(value)
        })
        .await
        .map_err(internal)??;
        output(reply)
    }
}

fn visible_run(core: &crate::Core, remote: bool, run_id: &str) -> Result<WorkflowRun> {
    let run = core.workflow_run(run_id)?;
    if remote && authorized_directory(core, Path::new(&run.cwd)).is_err() {
        return Err(crate::not_found("Unknown workflow run"));
    }
    Ok(run)
}
