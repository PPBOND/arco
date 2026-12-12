"""Build a test-only archive from the pre-culling Arco 0.5.50 source archive."""
from pathlib import Path
import tarfile,io,hashlib
folder=Path(".orchestra/astra048")
dst=folder/"astra048-c6.tar.gz"
src=folder/"astra048-c2.tar.gz"
assert hashlib.sha256(src.read_bytes()).hexdigest()=="1319b2a999ebda46da0bd849ac818503a6520b473a59badb3ebabf90b8a6d9b7"
def apply(name,code):
    if name=="typography.rs":
        code=code.replace("pub(crate) const INLINE_SCALE: f32 = 0.92;", '''pub(crate) static MODE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub(crate) fn enabled(bit:usize) -> bool { MODE.load(std::sync::atomic::Ordering::Relaxed) & bit != 0 }
pub(crate) fn inline() -> f32 { if enabled(2) { 0.8667 } else { 0.92 } }''')
        code=code.replace("BODY * match level",'''if enabled(4) {return BODY * match level {1=>1.3333,2=>1.1,_=>1.};}
    BODY * match level''').replace("if cjk { 1.75 }", "if cjk && enabled(4) { 1.7 } else if cjk { 1.75 }")
        code=code.replace("size * if mostly_cjk", "if enabled(4) {return size*1.55;} size * if mostly_cjk")
    if name=="user_message.rs":
        code=code.replace(".rounded((padding + 1.).min(18.))",".rounded(if crate::typography::enabled(4) {12.} else {(padding + 1.).min(18.)})")
    if name=="lib.rs":
        assert "if let [run] = runs" in code
        code=code.replace("if let [run] = runs","if !typography::enabled(1) && let [run] = runs")
    if name=="conversation_perf_tests.rs":
        code+='''
#[test]
#[ignore]
fn compare_chat_paint_paths() {
    let items=conversation_items(3000,"tail-marker-wheel");
    let mut samples: [Samples; 8] = std::array::from_fn(|_|Samples::default());
    // Measure identical scroll input in a single process, reversing the order.
    for mode in [0usize,1,2,4,7,7,4,2,1,0] {
        crate::typography::MODE.store(mode, std::sync::atomic::Ordering::Relaxed);
        let mut bench=Bench::new(loaded(&items),true);
        bench.reopen();
        bench.settle(30,None);
        let mut warmup=Samples::default();
        bench.wheel(-60.,20,&mut warmup);
        bench.wheel(60.,20,&mut warmup);
        for _ in 0..2 {
            bench.reopen();
            bench.settle(30,None);
            bench.wheel(-60.,125,&mut samples[mode]);
            bench.wheel(60.,125,&mut samples[mode]);
        }
    }
    for mode in [0usize,1,2,4,7] {
        println!("PATH {mode} {}",report(&samples[mode]));
    }
}
'''
    return code.replace("typography::INLINE_SCALE","typography::inline()")
with tarfile.open(src) as old, tarfile.open(dst,'x:gz',compresslevel=2) as new:
    for member in old:
        data=old.extractfile(member).read()
        if member.name.startswith('apps/windows-cpui/src/') and member.name.endswith('.rs'):
            newdata=apply(Path(member.name).name,data.decode().replace('\r\n','\n')).encode()
            if newdata!=data.replace(b'\r\n',b'\n'):
                print(member.name)
                data=newdata
        member.size=len(data)
        new.addfile(member,io.BytesIO(data))
print(hashlib.sha256(dst.read_bytes()).hexdigest())
