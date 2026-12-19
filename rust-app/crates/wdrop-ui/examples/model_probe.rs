use serde_json::{Value, json};
use std::{collections::BTreeMap, error::Error, io, sync::Arc};
use wdrop_agent::{
    AgentPolicySource, AgentService, AgentSettings, ApprovalCoordinator, ApprovalEvent,
    CategoryNameSource, DefaultImagePreview, IdentityStrength, PeerIdentity, SystemClock,
};
use wdrop_agent_protocol::{AgentTool, CallToken, MCP_MODERN_VERSION, McpAction, McpSession};
use wdrop_domain::{AgentDecision, ClassificationPlan, ClassificationScope};
use wdrop_intelligence::{
    Catalog, Failure, Provider, QueueHost, Settings, SuggestionTrial, Worker,
};
use wdrop_persistence::{ClassificationStore, DatabaseWriter};

#[derive(Default)]
struct Fixture(std::sync::RwLock<Catalog>);

impl AgentPolicySource for Fixture {
    fn settings(&self) -> AgentSettings {
        AgentSettings {
            enabled: true,
            may_write: true,
            ..Default::default()
        }
    }
}

impl CategoryNameSource for Fixture {
    fn names(&self) -> BTreeMap<String, Vec<String>> {
        self.0.read().unwrap().searchable_names()
    }
}

struct Queue {
    fixture: Arc<Fixture>,
    settings: Settings,
    key: String,
}

impl QueueHost for Queue {
    fn enabled(&self) -> bool {
        true
    }
    fn key_rejected(&self) -> bool {
        false
    }
    fn revision(&self) -> u64 {
        0
    }
    fn settings(&self) -> Settings {
        self.settings.clone()
    }
    fn key(&self) -> Result<Option<String>, Failure> {
        Ok(Some(self.key.clone()))
    }
    fn catalog(&self) -> Catalog {
        self.fixture.0.read().unwrap().clone()
    }
    fn threshold(&self) -> f64 {
        0.6
    }
    fn scope(&self) -> ClassificationScope {
        ClassificationScope {
            since: [None, Some(1.0), Some(1.0)],
            ignored_apps: Vec::new(),
            excerpt_length: 4000,
            epoch: 0,
        }
    }
    fn scope_current(&self, scope: &ClassificationScope) -> bool {
        *scope == self.scope()
    }
}

fn mcp(
    service: &AgentService,
    peer: &PeerIdentity,
    method: &str,
    mut params: Value,
) -> Result<Value, Box<dyn Error>> {
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": MCP_MODERN_VERSION,
        "io.modelcontextprotocol/clientInfo": {"name":"wdrop probe"}
    });
    let frame = json!({"jsonrpc":"2.0", "id":1, "method":method, "params":params});
    let mut session = McpSession::new(env!("CARGO_PKG_VERSION"));
    let reply = match session.receive(&serde_json::to_vec(&frame)?) {
        McpAction::Reply(reply) => reply,
        McpAction::Call { id, modern, call } => {
            let result = service.handle(peer, call, &CallToken::new());
            McpSession::reply(id, modern, &result)
        }
        _ => return Err("MCP 未返回结果".into()),
    };
    if reply["id"] != 1 || reply["result"]["resultType"] != "complete" {
        return Err("MCP 响应格式错误".into());
    }
    Ok(reply["result"].clone())
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let url = args.next().ok_or("缺少网关地址")?;
    let model = args.next().ok_or("缺少模型名")?;
    let mut key = String::new();
    io::stdin().read_line(&mut key)?;
    let settings = |provider| Settings::load(provider, model.clone(), url.clone());
    let general = settings(Provider::Responses).connect(&key)?;
    let chat = settings(Provider::Chat).connect(&key)?;
    let classifier = settings(Provider::ResponsesClassifier).connect(&key)?;
    let directory = tempfile::tempdir()?;
    let database = directory.path().join("probe.sqlite");
    let writer = DatabaseWriter::open(&database)?;
    let fixture = Arc::new(Fixture::default());
    fixture
        .0
        .write()
        .unwrap()
        .rename_builtin("invoice_receipt", "报销凭证");
    let peer = PeerIdentity {
        key: "probe".into(),
        strength: IdentityStrength::UnverifiedPath,
        signing_identifier: None,
        package_identity: None,
        executable_path: "probe".into(),
        script_path: None,
        session: None,
    };
    let service = AgentService::new(
        writer,
        fixture.clone(),
        fixture.clone(),
        Arc::new(ApprovalCoordinator::new()),
        Arc::new(SystemClock),
        Arc::new(DefaultImagePreview),
    );
    let tools = mcp(&service, &peer, "tools/list", json!({}))?;
    let tools = tools["tools"].as_array().ok_or("MCP 缺少工具列表")?;
    if tools.len() != AgentTool::ALL.len() {
        return Err("工具数量不匹配".into());
    }
    let call = |tool: AgentTool, arguments: Value| -> Result<Value, Box<dyn Error>> {
        let result = mcp(
            &service,
            &peer,
            "tools/call",
            json!({"name":tool.name(), "arguments":arguments}),
        )?;
        let data = &result["structuredContent"];
        if result["isError"] != false || data["untrusted_content"] != true {
            return Err(format!("MCP 工具失败：{}", data["error"]["code"]).into());
        }
        Ok(data.clone())
    };
    let models = general.models()?;
    if !models.contains(&model) {
        return Err("模型列表中找不到指定模型".into());
    }
    println!("模型列表：{} 个，包含指定模型", models.len());
    println!("Responses 连接：{:?}", general.test_connection(&database)?);
    println!(
        "Chat Completions 连接：{:?}",
        chat.test_connection(&database)?
    );
    println!(
        "Responses 决策连接：{:?}",
        classifier.test_connection(&database)?
    );
    let events = service.approval().events();
    let added = std::thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..500 {
                if let Ok(ApprovalEvent::Show(card)) = events.try_recv() {
                    assert_eq!(card.record.client_key, peer.key);
                    assert!(card.scope.may_write && !card.scope.reads_clipboard);
                    service.approval().submit(card.id, AgentDecision::Allowed);
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("未收到首次审批请求");
        });
        call(
            AgentTool::AddToShelf,
            json!({"text":"星轨天文馆 电子发票 Invoice #1234，项目：展览门票，价税合计：120 元。已付款。"}),
        )
    })?;
    println!("MCP 发现 {} 个工具，首次审批和写入成功", tools.len());
    let queue = Queue {
        fixture: fixture.clone(),
        settings: settings(Provider::ResponsesClassifier),
        key,
    };
    Worker::default().tick(&queue, &database)?;
    let mut store = ClassificationStore::open(&database)?;
    if store.count(Some("invoice_receipt"))? != 1 {
        return Err("未写入预期的发票分类".into());
    }
    println!("Responses 分类队列：发票票据已写入");
    let tool = AgentTool::SearchItems;
    let args = general.generate_json(
        "Return arguments for a search tool as JSON.",
        "Search for the exact keyword 星轨. Set limit to 1. Only provide query and limit.",
        tools
            .iter()
            .find(|entry| entry["name"] == tool.name())
            .ok_or("缺少搜索工具")?["inputSchema"]
            .clone(),
    )?;
    let args: Value = serde_json::from_str(&args)?;
    if args != json!({"query":"星轨", "limit":1}) {
        return Err("搜索参数不匹配".into());
    }
    let found = call(tool, args)?;
    if !added["id"].is_string()
        || found["items"][0]["id"] != added["id"]
        || found["items"][0]["category"] != "invoice_receipt"
    {
        return Err("搜索结果不匹配".into());
    }
    println!("Responses → Agent：已命中同一条目和分类");
    for name in ["发票票据", "Invoices & Receipts", "报销凭证"] {
        if call(tool, json!({"category":name}))?["items"][0]["id"] != added["id"] {
            return Err("类目别名搜索失败".into());
        }
    }
    println!("MCP 新旧类目名和双语搜索通过");
    for control in [
        "个人简历 CV：求职意向软件工程师，教育背景计算机本科，五年开发工作经历。",
        "项目例会会议纪要：本周决议、任务负责人和下周待办事项。",
        "fn sum(values: &[i32]) -> i32 { values.iter().sum() }",
        "办公用品收据 Receipt #456，打印纸两包，实付 60 元。",
    ] {
        call(AgentTool::AddToShelf, json!({"text":control}))?;
    }
    for dish in [
        "番茄炒蛋",
        "红烧肉",
        "麻婆豆腐",
        "清蒸鱼",
        "咖喱鸡",
        "玉米浓汤",
        "葱油拌面",
        "蒜蓉茄子",
    ] {
        call(
            AgentTool::AddToShelf,
            json!({"text":format!("{dish}食谱：食材、配比、火候和烹饪步骤")}),
        )?;
    }
    let mut worker = Worker::default();
    for _ in 0..12 {
        if !worker.tick(&queue, &database)? {
            break;
        }
    }
    let sample_count = store.samples(&queue.scope(), false)?.len();
    let mut categories = store.prepare(
        "SELECT COALESCE(category,'未分类'),COUNT(*) FROM item GROUP BY category ORDER BY category",
    )?;
    for row in categories.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })? {
        let (category, count) = row?;
        println!("初分类：{category} {count}");
    }
    drop(categories);
    if sample_count < 5 {
        return Err("自动分类后可用于建议的样本不足".into());
    }
    println!("Responses 初次自动分类后可用于建议的条目：{sample_count}");
    let mut trial = SuggestionTrial::propose(
        &database,
        &queue.scope(),
        queue.catalog(),
        "zh-Hans",
        &general,
        classifier,
        queue.threshold(),
        || true,
    )?
    .ok_or("未生成候选类目")?;
    println!("Responses 建议试算：{} 条", trial.item_count());
    let report = |hits, overlap, compared| {
        println!("候选试算：命中 {hits} 条，重叠 {overlap}/{compared}");
    };
    let first = trial.evaluate_with_counts(|| true, report);
    let (suggestions, rejected) = match first {
        Err(error @ (Failure::Connection | Failure::Server(_))) => {
            println!(
                "试算中断：{error:?}，已处理 {}/{}，仅续试未完成项一次",
                trial.completed_count(),
                trial.item_count()
            );
            std::thread::sleep(std::time::Duration::from_secs(2));
            trial.evaluate_with_counts(|| true, report)?
        }
        result => result?,
    };
    let candidate = suggestions.first().ok_or("没有候选通过试算")?;
    println!(
        "通过：{}，命中 {} 条，淘汰 {rejected} 项",
        candidate.proposal.name,
        candidate.matched_ids.len()
    );
    let proposal = &candidate.proposal;
    let key = fixture
        .0
        .write()
        .unwrap()
        .add(
            &proposal.name,
            &proposal.description,
            &proposal.english_name,
        )
        .ok_or("无法添加类目")?;
    let plan = ClassificationPlan {
        ids: candidate.matched_ids.clone(),
        estimate: 0,
        redo: true,
        scope: queue.scope(),
    };
    let queued = store.enqueue(&plan, || true)?;
    if queued != plan.ids.len() {
        return Err("采纳后入队数量错误".into());
    }
    let mut worker = Worker::default();
    for _ in 0..queued {
        if !worker.tick(&queue, &database)? {
            break;
        }
    }
    let saved = store.count(Some(&key))?;
    println!("采纳后：入队 {queued}，写入新类目 {saved}");
    let results = call(tool, json!({"category":proposal.name}))?;
    if saved != queued || results["items"].as_array().map(Vec::len) != Some(saved) {
        return Err("重新分类或 MCP 查询结果不一致".into());
    }
    println!("采纳 AI 建议并重新分类：{saved} 条，MCP 查询一致");
    if !service.set_decision(&peer.key, AgentDecision::Denied)? {
        return Err("授权状态错误".into());
    }
    let denied = mcp(
        &service,
        &peer,
        "tools/call",
        json!({"name":"list_collections"}),
    )?;
    if denied["structuredContent"]["error"]["code"] != "access_denied"
        || service.activity(1)?[0].record.outcome != "access_denied"
    {
        return Err("撤权或审计失败".into());
    }
    println!("MCP 撤销授权和拒绝审计通过");
    Ok(())
}
