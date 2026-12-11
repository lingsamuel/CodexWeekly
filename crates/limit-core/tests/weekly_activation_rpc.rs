use limit_core::weekly_activation_rpc::{activate_weekly_window, ActivationOutcome};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{
    split, AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf,
};
use tokio::time::timeout;

struct Server {
    reader: BufReader<ReadHalf<DuplexStream>>,
    writer: WriteHalf<DuplexStream>,
}

impl Server {
    fn new(stream: DuplexStream) -> Self {
        let (reader, writer) = split(stream);
        Self {
            reader: BufReader::new(reader),
            writer,
        }
    }

    async fn read(&mut self, expected_method: &str) -> Value {
        let mut text = String::new();
        assert_ne!(self.reader.read_line(&mut text).await.unwrap(), 0);
        let message: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(message["method"], expected_method);
        message
    }

    async fn send(&mut self, value: Value) {
        let encoded = value.to_string() + "\n";
        self.writer.write_all(encoded.as_bytes()).await.unwrap();
    }

    async fn reply(&mut self, method: &str, result: Value) {
        let request = self.read(method).await;
        self.send(json!({"id":request["id"],"result":result})).await;
    }

    async fn prepare(&mut self, instruction_sources: Value) {
        self.reply("initialize", json!({})).await;
        self.read("initialized").await;
        self.reply("config/read", json!({"config":{
            "features":{"apps":false,"plugins":false,"memories":false,"hooks":false,"shell_tool":false,
                "multi_agent":false,"multi_agent_v2":false,"remote_plugin":false},
            "mcp_servers":{},"web_search":"disabled"
        }})).await;
        self.reply(
            "account/rateLimits/read",
            json!({"accountId":"sample-account","rateLimits":{
                "primary":{"windowDurationMins":10080,"usedPercent":0,"resetsAt":605800}
            }}),
        )
        .await;
        self.reply("account/read", json!({"account":{"type":"chatgpt"}}))
            .await;
        self.reply("thread/start", json!({
            "thread":{"id":"temp-thread","ephemeral":true},"modelProvider":"openai","instructionSources":instruction_sources
        })).await;
    }

    async fn turn_ended(&mut self, status: &str) {
        self.send(json!({"method":"turn/completed","params":{"threadId":"temp-thread","turn":{"id":"temp-turn","status":status}}})).await;
    }

    async fn expect_interrupt(&mut self) {
        let interrupt = self.read("turn/interrupt").await;
        assert_eq!(
            interrupt["params"],
            json!({"threadId":"temp-thread","turnId":"temp-turn"})
        );
        self.send(json!({"id":interrupt["id"],"result":{}})).await;
        self.turn_ended("interrupted").await;
    }
}

#[tokio::test(start_paused = true)]
async fn waits_past_local_turn_start_and_interrupts_on_matching_model_output() {
    let (stream, server) = tokio::io::duplex(16384);
    let (reader, mut writer) = split(stream);
    let mut reader = BufReader::new(reader);
    let client = activate_weekly_window(
        &mut reader,
        &mut writer,
        "test",
        || 1000,
        |quota| {
            assert_eq!(quota.sample.resets_at, Some(605800));
            Ok(Some(1))
        },
    );
    let mock = async {
        let mut server = Server::new(server);
        server.prepare(json!([])).await;
        let start = server.read("turn/start").await;
        assert_eq!(
            start["params"]["input"],
            json!([{"type":"text","text":"只回复 OK。"}])
        );
        server.send(json!({"id":start["id"],"result":{"turn":{"id":"temp-turn","status":"inProgress"}}})).await;
        server.send(json!({"method":"turn/started","params":{"threadId":"temp-thread","turn":{"id":"temp-turn"}}})).await;
        server.send(json!({"method":"item/agentMessage/delta","params":{"threadId":"other","turnId":"temp-turn","delta":"unrelated"}})).await;
        assert!(
            timeout(Duration::from_millis(5), server.read("turn/interrupt"))
                .await
                .is_err()
        );
        server.send(json!({"method":"item/agentMessage/delta","params":{"threadId":"temp-thread","turnId":"temp-turn","delta":"OK"}})).await;
        server.expect_interrupt().await;
    };
    let (outcome, ()) = tokio::join!(client, mock);
    assert_eq!(
        outcome.unwrap(),
        ActivationOutcome::Attempted {
            number: 1,
            output_received: true
        }
    );
}

#[tokio::test(start_paused = true)]
async fn times_out_and_interrupts_the_known_turn_without_claiming_model_output() {
    let (stream, server) = tokio::io::duplex(16384);
    let (reader, mut writer) = split(stream);
    let mut reader = BufReader::new(reader);
    let client = activate_weekly_window(&mut reader, &mut writer, "test", || 1000, |_| Ok(Some(2)));
    let mock = async {
        let mut server = Server::new(server);
        server.prepare(json!([])).await;
        server
            .reply("turn/start", json!({"turn":{"id":"temp-turn"}}))
            .await;
        server.expect_interrupt().await;
    };
    let (outcome, ()) = tokio::join!(client, mock);
    assert_eq!(
        outcome.unwrap(),
        ActivationOutcome::Attempted {
            number: 2,
            output_received: false
        }
    );
}

#[tokio::test]
async fn finishes_if_the_completed_event_arrives_before_the_start_response() {
    let (stream, server) = tokio::io::duplex(16384);
    let (reader, mut writer) = split(stream);
    let mut reader = BufReader::new(reader);
    let client = activate_weekly_window(&mut reader, &mut writer, "test", || 1000, |_| Ok(Some(3)));
    let mock = async {
        let mut server = Server::new(server);
        server.prepare(json!([])).await;
        server.read("turn/start").await;
        server.turn_ended("completed").await;
    };
    let (outcome, ()) = tokio::join!(client, mock);
    assert_eq!(
        outcome.unwrap(),
        ActivationOutcome::Attempted {
            number: 3,
            output_received: true
        }
    );
}

#[tokio::test]
async fn refuses_to_spend_an_attempt_when_instructions_were_loaded() {
    let (stream, server) = tokio::io::duplex(16384);
    let (reader, mut writer) = split(stream);
    let mut reader = BufReader::new(reader);
    let client = activate_weekly_window(
        &mut reader,
        &mut writer,
        "test",
        || 1000,
        |_| panic!("不应保留已继承用户指令的会话"),
    );
    let mock = async {
        Server::new(server)
            .prepare(json!(["/test/AGENTS.md"]))
            .await;
    };
    let (outcome, ()) = tokio::join!(client, mock);
    assert!(outcome.is_err());
}
