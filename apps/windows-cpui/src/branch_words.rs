use super::MergeState;

// Desktop-only labels, in the same locale order as the bundled product.
macro_rules! labels {
    ($($key:ident: $row:expr,)+) => {
        pub(super) struct Words {$(pub $key: &'static str,)+}
        const fn at(i:usize)->Words {Words {$($key:$row[i],)+}}
    }
}
labels! {
    changes: ["Changes","未提交","未提交","未コミット","변경","Cambios","Änderungen","Modifiés"],
    ahead: ["Unpushed","未推送","未推送","未送信","미전송","Sin subir","Lokal","À pousser"],
    remote: ["Remote","远端","遠端","リモート","원격","Remoto","Remote","Distant"],
    merge: ["Merge","合并","合併","マージ","병합","Fusión","Merge","Fusion"],
    published: ["Published","已发布","已發佈","公開済み","게시됨","Publicado","Publiziert","Publié"],
    local: ["Local","仅本地","僅本機","ローカル","로컬","Local","Lokal","Local"],
    branches: ["View a local branch tip","查看本地分支最新提交","查看本機分支最新提交","ブランチの最新コミット","로컬 브랜치 최신 커밋","Ver último commit","Letzten Commit ansehen","Voir le dernier commit"],
    failed: ["Could not read repository","无法读取仓库","無法讀取儲存庫","読み込み失敗","저장소 읽기 실패","Error al leer","Lesefehler","Lecture impossible"],
    fetch: ["Last fetch","上次抓取","上次擷取","最終取得","마지막 가져오기","Última descarga","Letzter Abruf","Dernier fetch"],
    never: ["No fetch recorded","暂无抓取记录","暫無擷取記錄","取得記録なし","기록 없음","Sin registros","Kein Abruf","Aucun fetch"],
    lead: ["ahead","领先","領先","先行","앞섬","por delante","voraus","en avance"],
    behind: ["behind","落后","落後","遅れ","뒤처짐","por detrás","zurück","en retard"],
    unknown: ["Comparison unavailable","暂时无法比较","暫時無法比較","比較できません","비교할 수 없음","Sin comparación","Kein Vergleich","Comparaison impossible"],
    no_upstream: ["No remote tracking ref","暂无远端跟踪记录","暫無遠端追蹤記錄","追跡先なし","추적 정보 없음","Sin seguimiento","Kein Tracking","Aucun suivi"],
    conflict: ["Conflict","有冲突","有衝突","競合","충돌","Conflicto","Konflikt","Conflit"],
    dirty: ["Uncommitted changes","有未提交的改动","有未提交的變更","未コミットの変更","커밋되지 않은 변경","Cambios pendientes","Lokale Änderungen","Changements locaux"],
    synced: ["Up to date locally","与本地远端记录同步","與本機遠端記錄同步","追跡先と同期済み","추적 정보와 동기화됨","Sincronizado","Synchronisiert","Synchronisé"],
    push: ["Unpushed commits","有提交待推送","有提交待推送","未送信のコミット","전송할 커밋","Por subir","Ausstehender Push","Commits à pousser"],
    pull: ["Behind upstream","落后于上游分支","落後於上游分支","追跡先より遅れています","업스트림보다 뒤처짐","Por descargar","Upstream voraus","En retard"],
    diverged: ["Branches have diverged","本地与远端分支已分叉","本機與遠端分支已分岔","分岐しています","브랜치가 갈라짐","Ramas divergentes","Abgezweigt","Branches divergentes"],
    requests: ["Pull / merge requests","合并请求","合併請求","マージリクエスト","병합 요청","Solicitudes","Merge Requests","Demandes de fusion"],
    no_forge: ["No GitHub.com or GitLab.com remote","未关联 GitHub.com 或 GitLab.com","未關聯 GitHub.com 或 GitLab.com","対応するリモートなし","지원되는 원격 없음","Sin remoto compatible","Kein unterstütztes Remote","Aucun dépôt compatible"],
    install: ["To view requests, install","查看关联请求需安装","查看關聯請求需安裝","表示には次が必要です","설치 필요","Instala","Benötigt","Installer"],
    none: ["No matching requests","暂无关联请求","暫無關聯請求","該当なし","요청 없음","Sin solicitudes","Keine Anfragen","Aucune demande"],
    timeout: ["Request timed out","查询超时","查詢逾時","タイムアウト","시간 초과","Tiempo agotado","Zeitüberschreitung","Délai dépassé"],
    auth: ["Check sign-in and network","请检查登录状态和网络","請檢查登入狀態和網路","接続とログインを確認","로그인 및 연결 확인","Revisa el acceso","Anmeldung prüfen","Vérifier la connexion"],
    query: ["Check requests","查询合并请求","查詢合併請求","確認","조회","Consultar","Prüfen","Vérifier"],
    open: ["Open","打开","開啟","開く","열기","Abrir","Öffnen","Ouvrir"],
    active: ["Open","待合并","待合併","進行中","진행 중","Abierta","Offen","Ouvert"],
    draft: ["Draft","草稿","草稿","下書き","초안","Borrador","Entwurf","Brouillon"],
    ready: ["Mergeable","可合并","可合併","可能","가능","Posible","Möglich","Possible"],
    merged: ["Merged","已合并","已合併","完了","병합됨","Fusionada","Gemergt","Fusionné"],
    closed: ["Closed","已关闭","已關閉","終了","닫힘","Cerrada","Zu","Fermé"],
}

pub(super) fn get(language: &str) -> &'static Words {
    static ALL: [Words; 8] = [at(0), at(1), at(2), at(3), at(4), at(5), at(6), at(7)];
    &ALL[match language {
        "zh" => 1,
        "zh-Hant" => 2,
        "ja" => 3,
        "ko" => 4,
        "es" => 5,
        "de" => 6,
        "fr" => 7,
        _ => 0,
    }]
}

impl Words {
    pub(super) fn status(&self, merge: MergeState) -> &'static str {
        match merge {
            MergeState::Open => self.active,
            MergeState::Draft => self.draft,
            MergeState::Ready => self.ready,
            MergeState::Conflict => self.conflict,
            MergeState::Closed => self.closed,
            MergeState::Merged => self.merged,
        }
    }
}
