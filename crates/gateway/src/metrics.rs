//! The gateway's metrics, in Prometheus's text format on a port of their own: totals by route,
//! tags, outcome, and engine, and never a person, key, session, request, prompt, or answer.

use std::time::Duration;

use prometheus_client::encoding::EncodeLabelSet;
use prometheus_client::encoding::text::encode;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::metrics::histogram::Histogram;
use prometheus_client::registry::{Registry, Unit};

use crate::fields::Usage;

const FIRST_TOKEN_BUCKETS: [f64; 15] = [
    0.05, 0.1, 0.2, 0.3, 0.5, 0.75, 1.0, 1.5, 2.5, 5.0, 10.0, 20.0, 30.0, 60.0, 120.0,
];

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct Answered {
    route: &'static str,
    tags: String,
    outcome: &'static str,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct Tokens {
    engine: String,
    kind: &'static str,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct Client {
    kind: &'static str,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct Engine {
    engine: String,
    state: &'static str,
}

pub struct Metrics {
    registry: Registry,
    requests: Family<Answered, Counter>,
    tokens: Family<Tokens, Counter>,
    first_token: Family<Client, Histogram, fn() -> Histogram>,
    engine_requests: Family<Engine, Gauge>,
    /// Control's counts, with no labels, and none while control can't decide.
    users: Family<[(&'static str, &'static str); 0], Gauge>,
    sessions: Family<[(&'static str, &'static str); 0], Gauge>,
}

impl Default for Metrics {
    fn default() -> Self {
        let requests = Family::<Answered, Counter>::default();
        let tokens = Family::<Tokens, Counter>::default();
        let first_token: Family<Client, Histogram, fn() -> Histogram> =
            Family::new_with_constructor(|| Histogram::new(FIRST_TOKEN_BUCKETS));
        let engine_requests = Family::<Engine, Gauge>::default();
        let users = Family::default();
        let sessions = Family::default();
        let mut root = Registry::default();
        root.register("l8s_users", "Users control knows", users.clone());
        root.register(
            "l8s_sessions",
            "Sessions control knows, open or not yet ended",
            sessions.clone(),
        );
        let registry = root.sub_registry_with_prefix("l8s_gateway");
        registry.register(
            "requests",
            "Requests by route, the tags of their key, and how they ended: ok, cut, engine_error, or the refusal's code",
            requests.clone(),
        );
        registry.register(
            "tokens",
            "Prompt and completion tokens each engine reported in its answers",
            tokens.clone(),
        );
        registry.register_with_unit(
            "first_token",
            "Time from a request's arrival to the first event of its streamed answer, for agents (requests with tools) and chat",
            Unit::Seconds,
            first_token.clone(),
        );
        registry.register(
            "engine_requests",
            "Requests each engine is running, and those waiting for it",
            engine_requests.clone(),
        );
        Self {
            registry: root,
            requests,
            tokens,
            first_token,
            engine_requests,
            users,
            sessions,
        }
    }
}

impl Metrics {
    pub fn request(&self, route: &'static str, tags: &str, outcome: &'static str) {
        self.requests
            .get_or_create(&Answered {
                route,
                tags: tags.to_owned(),
                outcome,
            })
            .inc();
    }

    pub fn tokens(&self, engine: &str, usage: Usage) {
        for (kind, count) in [("prompt", usage.prompt), ("completion", usage.completion)] {
            if let Some(count) = count {
                self.tokens
                    .get_or_create(&Tokens {
                        engine: engine.to_owned(),
                        kind,
                    })
                    .inc_by(count);
            }
        }
    }

    pub fn first_token(&self, agent: bool, after: Duration) {
        let kind = if agent { "agent" } else { "chat" };
        self.first_token
            .get_or_create(&Client { kind })
            .observe(after.as_secs_f64());
    }

    /// The metrics as Prometheus reads them, with each engine's requests as `engines` counts them,
    /// its name, those running, and those waiting, and control's `users` and `sessions`.
    pub fn encode<'a>(
        &self,
        engines: impl IntoIterator<Item = (&'a str, usize, usize)>,
        users: Option<usize>,
        sessions: Option<usize>,
    ) -> String {
        for (family, count) in [(&self.users, users), (&self.sessions, sessions)] {
            if let Some(count) = count {
                family
                    .get_or_create(&[])
                    .set(i64::try_from(count).unwrap_or(i64::MAX));
            } else {
                family.clear();
            }
        }
        for (engine, running, waiting) in engines {
            for (state, count) in [("running", running), ("waiting", waiting)] {
                self.engine_requests
                    .get_or_create(&Engine {
                        engine: engine.to_owned(),
                        state,
                    })
                    .set(i64::try_from(count).unwrap_or(i64::MAX));
            }
        }
        let mut text = String::new();
        if let Err(error) = encode(&mut text, &self.registry) {
            tracing::warn!(%error, "couldn't encode the metrics");
        }
        text
    }
}
