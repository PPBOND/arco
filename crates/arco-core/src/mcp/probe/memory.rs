use super::*;

fn read_ok(result: &Value) -> bool {
    result["isError"] != true
        && result["content"].as_array().is_some_and(|items| {
            !items.is_empty()
                && items.iter().all(|item| {
                    item["text"].as_str().is_some_and(|text| {
                        let text = text.trim();
                        !text.is_empty()
                            && !text.contains("URLError")
                            && !text.starts_with("Hindsight unavailable")
                    })
                })
        })
}

#[test]
fn memory_errors_are_not_successful_reads() {
    for text in [
        "",
        "   ",
        "Hindsight unavailable or invalid request: URLError",
        "URLError",
    ] {
        assert!(!read_ok(&json!({"content":[{"text":text}]})))
    }
    assert!(!read_ok(
        &json!({"isError":true,"content":[{"text":"failed"}]})
    ));
    assert!(!read_ok(&json!({"content":[]})));
    assert!(read_ok(&json!({"content":[{"text":"[]"}]})));
}

#[test]
#[ignore = "requires the existing local DevSessionArchive connector and authorized VM"]
fn live_vm_hindsight() {
    let server = host::connector().expect("Existing local connector");
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async{
        let deadline=tokio::time::Instant::now()+Duration::from_secs(60);
        tokio::time::timeout_at(deadline,async{
            let mut transport=Transport::open(&server,Path::new(""),deadline).await.unwrap();
            let tools=transport.list(&server).await.unwrap();
            for (id,name,args) in [(30,"coding_rules",json!({})),(31,"recall",json!({"scope":"project","query":"Arco MCP connectivity check"}))]{
                assert!(tools.iter().any(|t|t.name==name));
                let request=json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}});
                let result=transport.send(&server,request,VERSION).await.unwrap();
                assert!(read_ok(&result),"{name} read failed");
            }
            assert!(transport.close(&server).await);
        }).await.unwrap();
    });
}
