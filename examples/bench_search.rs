use std::collections::HashSet;
use std::time::Instant;

use anycli::search::{BM25FInvertedIndex, FieldSpec, IndexDocument};

struct LabeledQuery {
    query: &'static str,
    relevant_ids: &'static [&'static str],
}

struct BenchRow {
    corpus_size: usize,
    r1: f64,
    r3: f64,
    r5: f64,
    mrr: f64,
    ndcg5: f64,
    build_ms: f64,
    p50_ms: f64,
    p95_ms: f64,
}

fn tool_field_specs() -> Vec<FieldSpec> {
    vec![
        FieldSpec {
            name: "tool".to_string(),
            weight: 4.0,
            b: 0.5,
        },
        FieldSpec {
            name: "server".to_string(),
            weight: 2.5,
            b: 0.3,
        },
        FieldSpec {
            name: "description".to_string(),
            weight: 1.5,
            b: 0.75,
        },
        FieldSpec {
            name: "params".to_string(),
            weight: 1.0,
            b: 0.5,
        },
    ]
}

fn skill_field_specs() -> Vec<FieldSpec> {
    vec![
        FieldSpec {
            name: "name".to_string(),
            weight: 4.0,
            b: 0.5,
        },
        FieldSpec {
            name: "tags".to_string(),
            weight: 2.5,
            b: 0.4,
        },
        FieldSpec {
            name: "triggers".to_string(),
            weight: 2.2,
            b: 0.4,
        },
        FieldSpec {
            name: "description".to_string(),
            weight: 1.8,
            b: 0.75,
        },
        FieldSpec {
            name: "headings".to_string(),
            weight: 1.4,
            b: 0.5,
        },
        FieldSpec {
            name: "body".to_string(),
            weight: 0.8,
            b: 0.8,
        },
        FieldSpec {
            name: "resources".to_string(),
            weight: 0.6,
            b: 0.4,
        },
    ]
}

fn make_tool_doc(server: &str, tool: &str, desc: &str, params: &[&str]) -> IndexDocument {
    let id = format!("{server}/{tool}");
    IndexDocument {
        id: id.clone(),
        primary_name: id,
        fields: vec![
            tool.to_string(),
            server.to_string(),
            desc.to_string(),
            params.join(" "),
        ],
    }
}

fn generate_mcp_tools(target: usize) -> Vec<IndexDocument> {
    let mut docs = Vec::with_capacity(target);
    let mut seen = HashSet::new();

    let mut push_tool = |server: &str, tool: &str, desc: &str, params: &[&str]| -> bool {
        if docs.len() >= target {
            return false;
        }
        let id = format!("{server}/{tool}");
        if seen.insert(id) {
            docs.push(make_tool_doc(server, tool, desc, params));
        }
        docs.len() < target
    };

    let curated: &[(&str, &str, &str, &[&str])] = &[
        (
            "github",
            "create_pull_request",
            "Create a new pull request between branches in a GitHub repository",
            &["owner", "repo", "title", "head", "base"],
        ),
        (
            "github",
            "list_pull_requests",
            "List open or closed pull requests for a GitHub repository",
            &["owner", "repo", "state"],
        ),
        (
            "github",
            "merge_pull_request",
            "Merge an approved GitHub pull request into the target branch",
            &["owner", "repo", "pull_number"],
        ),
        (
            "github",
            "create_issue",
            "Open a new issue with labels and assignees in a GitHub repository",
            &["owner", "repo", "title", "body"],
        ),
        (
            "github",
            "trigger_workflow",
            "Dispatch a GitHub Actions CI workflow run on a branch or tag",
            &["owner", "repo", "workflow_id", "ref"],
        ),
        (
            "github",
            "get_repository",
            "Retrieve metadata, visibility, and default branch for a GitHub repository",
            &["owner", "repo"],
        ),
        (
            "github",
            "list_workflow_runs",
            "List recent GitHub Actions CI pipeline workflow executions",
            &["owner", "repo", "status"],
        ),
        (
            "gitlab",
            "create_merge_request",
            "Create a new merge request in a GitLab project repository",
            &["project_id", "source_branch", "target_branch"],
        ),
        (
            "gitlab",
            "list_merge_requests",
            "List open merge requests for a GitLab project",
            &["project_id", "state"],
        ),
        (
            "kubernetes",
            "get_pod_logs",
            "Fetch stdout and stderr container logs from a Kubernetes pod",
            &["namespace", "pod_name", "container"],
        ),
        (
            "kubernetes",
            "list_pods",
            "List running and pending pods inside a Kubernetes cluster namespace",
            &["namespace", "label_selector"],
        ),
        (
            "kubernetes",
            "scale_deployment",
            "Scale the replica count of a Kubernetes deployment",
            &["namespace", "deployment_name", "replicas"],
        ),
        (
            "kubernetes",
            "rollback_deployment",
            "Rollback a failed Kubernetes deployment to a previous revision",
            &["namespace", "deployment_name", "revision"],
        ),
        (
            "postgres",
            "execute_sql_query",
            "Execute a read or write SQL query against a Postgres database",
            &["connection_id", "sql"],
        ),
        (
            "postgres",
            "get_slow_queries",
            "Analyze slow SQL queries using pg_stat_statements in Postgres",
            &["database", "min_duration_ms"],
        ),
        (
            "postgres",
            "explain_query_plan",
            "Run EXPLAIN ANALYZE on a Postgres SQL query to inspect execution plan",
            &["database", "sql"],
        ),
        (
            "postgres",
            "run_schema_migration",
            "Apply pending SQL schema migration scripts in a Postgres database",
            &["database", "target_version"],
        ),
        (
            "postgres",
            "backup_database",
            "Create a logical pg_dump backup snapshot of a Postgres database",
            &["database", "destination"],
        ),
        (
            "stripe",
            "create_refund",
            "Issue a full or partial payment refund for a Stripe charge or payment intent",
            &["charge_id", "amount"],
        ),
        (
            "stripe",
            "create_invoice",
            "Create a draft customer billing invoice in Stripe",
            &["customer_id", "currency"],
        ),
        (
            "stripe",
            "list_invoices",
            "List billing invoices and payment statuses for a Stripe customer",
            &["customer_id", "status"],
        ),
        (
            "aws_s3",
            "create_bucket",
            "Create a new Amazon AWS S3 object storage bucket with encryption",
            &["bucket_name", "region"],
        ),
        (
            "aws_lambda",
            "invoke_function",
            "Invoke a serverless AWS Lambda function with a JSON payload",
            &["function_name", "payload"],
        ),
        (
            "gcp_storage",
            "create_gcs_bucket",
            "Create a Google Cloud Storage bucket in a GCP project",
            &["project_id", "bucket_name"],
        ),
        (
            "slack",
            "send_message",
            "Post a formatted message to a Slack channel or direct conversation",
            &["channel_id", "text"],
        ),
        (
            "slack",
            "search_messages",
            "Search historical Slack messages by keyword, sender, or channel",
            &["query", "sort"],
        ),
        (
            "auth0",
            "create_user_token",
            "Issue an OAuth2 access token or login session for an Auth0 user",
            &["user_id", "audience"],
        ),
        (
            "auth0",
            "revoke_refresh_token",
            "Revoke an OAuth refresh token to terminate user authentication",
            &["token_id", "client_id"],
        ),
        (
            "cloudflare",
            "purge_cache",
            "Purge CDN edge cached URLs or tags on Cloudflare",
            &["zone_id", "files"],
        ),
        (
            "terraform",
            "apply_plan",
            "Apply an infrastructure-as-code Terraform execution plan",
            &["workspace", "plan_id"],
        ),
        (
            "notion",
            "search_pages",
            "Search workspace documentation pages and databases in Notion",
            &["query"],
        ),
        (
            "notion",
            "create_page",
            "Create a new documentation page inside a Notion workspace",
            &["parent_id", "title"],
        ),
        (
            "vercel",
            "set_environment_variable",
            "Configure an encrypted environment variable in a Vercel project",
            &["project_id", "key", "value"],
        ),
        (
            "sendgrid",
            "send_transactional_email",
            "Send a transactional email message via SendGrid API",
            &["to_email", "subject"],
        ),
    ];

    for &(s, t, d, p) in curated {
        push_tool(s, t, d, p);
    }

    let servers = [
        "github",
        "gitlab",
        "kubernetes",
        "aws_s3",
        "aws_ec2",
        "aws_iam",
        "aws_lambda",
        "gcp_storage",
        "gcp_bigquery",
        "postgres",
        "redis",
        "stripe",
        "linear",
        "jira",
        "notion",
        "slack",
        "datadog",
        "sentry",
        "cloudflare",
        "terraform",
        "docker",
        "figma",
        "vercel",
        "supabase",
        "mongodb",
        "elasticsearch",
        "auth0",
        "twilio",
        "sendgrid",
        "circleci",
        "vault",
        "prometheus",
        "grafana",
        "snowflake",
        "pagerduty",
        "okta",
        "shopify",
        "hubspot",
        "airtable",
        "confluence",
        "asana",
        "clickhouse",
        "kafka",
        "dynamodb",
        "pinecone",
        "argocd",
        "helm",
        "rabbitmq",
    ];
    let resources = [
        "workspace",
        "policy",
        "webhook",
        "snapshot",
        "schedule",
        "metric",
        "alert",
        "secret",
        "cluster",
        "endpoint",
        "template",
        "report",
        "audit_log",
        "pipeline",
        "artifact",
    ];
    let verbs = ["list", "get", "create", "update", "delete"];

    let mut round = 0usize;
    'outer_tools: loop {
        for &server in &servers {
            for &res in &resources {
                for &verb in &verbs {
                    let tool = if round == 0 {
                        format!("{verb}_{res}")
                    } else {
                        format!("{verb}_{res}_v{round}")
                    };
                    let desc = format!("{verb} {res} resource in {server} management server");
                    if !push_tool(server, &tool, &desc, &["id", "filter", "limit"]) {
                        break 'outer_tools;
                    }
                }
            }
        }
        round += 1;
    }

    docs
}

fn generate_skills(target: usize) -> Vec<IndexDocument> {
    let mut docs = Vec::with_capacity(target);
    let mut seen = HashSet::new();

    let mut push_skill = |name: &str,
                          desc: &str,
                          tags: &[&str],
                          triggers: &[&str],
                          headings: &[&str],
                          body: &str,
                          resources: &[&str]|
     -> bool {
        if docs.len() >= target {
            return false;
        }
        if seen.insert(name.to_string()) {
            docs.push(IndexDocument {
                id: name.to_string(),
                primary_name: name.to_string(),
                fields: vec![
                    name.to_string(),
                    tags.join(" "),
                    triggers.join(" "),
                    desc.to_string(),
                    headings.join(" "),
                    body.to_string(),
                    resources.join(" "),
                ],
            });
        }
        docs.len() < target
    };

    type SkillSeed<'a> = (
        &'a str,
        &'a str,
        &'a [&'a str],
        &'a [&'a str],
        &'a [&'a str],
        &'a str,
        &'a [&'a str],
    );
    let curated: &[SkillSeed<'_>] = &[
        ("kubernetes-crashloop-triage", "Diagnose CrashLoopBackOff, OOMKilled, and failing Kubernetes pods using logs and events", &["kubernetes", "k8s", "devops", "debugging"], &["debug crashloopbackoff", "k8s pod logs"], &["Inspect Pod Events", "Fetch Container Logs"], "Run kubectl describe pod and inspect container logs to identify OOM kills.", &["scripts/triage_pod.sh"]),
        ("postgres-query-optimization", "Analyze slow PostgreSQL SQL queries with EXPLAIN ANALYZE and design composite indexes", &["postgres", "postgresql", "sql", "database", "performance"], &["optimize slow sql", "pg performance"], &["Capture EXPLAIN ANALYZE", "Index Selection"], "Inspect pg_stat_statements and eliminate sequential scans.", &["scripts/top_slow_queries.sql"]),
        ("zero-downtime-schema-migration", "Execute safe expand-and-contract database schema migrations without table locks", &["database", "migration", "postgres", "sql"], &["safe schema migration", "migrate database"], &["Expand Phase", "Contract Phase"], "Set lock_timeout and create indexes CONCURRENTLY.", &["references/expand_contract.md"]),
        ("oauth2-pkce-implementation", "Implement OAuth 2.1 Authorization Code flow with PKCE and secure token rotation", &["oauth2", "auth", "security", "authentication"], &["add oauth login", "auth token flow"], &["Code Verifier", "Token Refresh"], "Use S256 code challenge and validate redirect URIs strictly.", &["references/rfc7636.md"]),
        ("github-actions-ci-pipeline", "Design fast, cached GitHub Actions CI workflows with matrix builds and security checks", &["ci", "github", "workflow", "pipeline"], &["setup ci pipeline", "github workflow"], &["Dependency Caching", "Matrix Testing"], "Configure concurrency cancellation and cache build artifacts.", &["assets/ci.yml"]),
        ("pull-request-review-checklist", "Perform thorough code review on pull requests checking correctness, security, and tests", &["git", "pr", "code-review", "github"], &["review pull request", "review pr"], &["Correctness", "Security Audit"], "Verify edge cases, backwards compatibility, and test coverage.", &["references/checklist.md"]),
        ("terraform-state-recovery", "Safely repair Terraform state drift, locked state files, and resource imports", &["terraform", "cloud", "devops", "iac"], &["fix terraform state", "unlock state"], &["State Backup", "Targeted Import"], "Back up remote state before running terraform state mv or import.", &["scripts/backup_state.sh"]),
        ("aws-s3-bucket-security", "Harden Amazon S3 buckets with Block Public Access, KMS encryption, and least-privilege policies", &["aws", "s3", "security", "cloud"], &["secure s3 bucket", "block public s3"], &["Block Public Access", "Default KMS Encryption"], "Enforce TLS-only bucket policies and enable access logging.", &["assets/s3_policy.json"]),
        ("react-performance-profiling", "Eliminate unnecessary React re-renders, bundle bloat, and hydration bottlenecks", &["frontend", "react", "performance", "javascript"], &["speed up react app", "frontend perf"], &["Flamegraph Profiling", "Memoization"], "Measure with React DevTools Profiler and lazy-load heavy routes.", &["references/profiler_guide.md"]),
        ("typescript-strict-migration", "Incrementally enable TypeScript strict mode across large JS/TS codebases", &["typescript", "ts", "javascript", "frontend"], &["migrate to strict ts", "typescript migration"], &["Per-Folder Tsconfig", "Nullability Guards"], "Enable strictNullChecks incrementally and replace implicit any.", &["scripts/check_strict.sh"]),
        ("stripe-webhook-idempotency", "Verify Stripe webhook signatures and process payment/invoice events idempotently", &["stripe", "payment", "billing", "webhooks"], &["handle stripe webhooks", "idempotent payment"], &["Signature Verification", "Event Deduplication"], "Verify Stripe-Signature header and deduplicate processed event IDs.", &["references/webhook_events.md"]),
        ("playwright-e2e-stabilization", "Eliminate flaky Playwright end-to-end browser tests with auto-waiting locators", &["testing", "playwright", "e2e", "frontend"], &["fix flaky playwright test"], &["Role-Based Locators", "Trace Viewer"], "Replace sleep timeouts with web-first assertions.", &["scripts/trace_failures.sh"]),
        ("production-outage-runbook", "Coordinate incident response triage, mitigation, and blameless postmortems during outages", &["incident-response", "sre", "oncall"], &["handle production outage", "sev1 runbook"], &["Mitigate Impact", "Postmortem"], "Establish an incident commander and roll back recent deploys.", &["references/postmortem_template.md"]),
        ("docker-multi-stage-build", "Create minimal, reproducible, non-root Docker container images using multi-stage builds", &["docker", "containers", "devops"], &["shrink docker image", "multi stage build"], &["Builder Stage", "Distroless Runtime"], "Copy lockfiles before source code and run as non-root UID.", &["assets/Dockerfile.template"]),
        ("redis-caching-patterns", "Design cache-aside, write-through, and TTL jitter strategies in Redis to prevent stampedes", &["redis", "databases", "caching", "performance"], &["prevent cache stampede", "redis cache design"], &["TTL Jitter", "Singleflight Locking"], "Use TTL jitter and singleflight locking for hot keys.", &["references/caching_patterns.md"]),
        ("git-interactive-rebase", "Clean up commit history with interactive rebase, squash, and safe force-with-lease", &["git", "vcs", "workflow"], &["squash git commits", "rebase branch"], &["Interactive Rebase", "Safe Push"], "Always use git push --force-with-lease on feature branches.", &[]),
        ("python-async-concurrency", "Structure high-throughput Python asyncio services with bounded semaphores and timeouts", &["python", "py", "backend", "async"], &["python asyncio patterns"], &["TaskGroup", "Bounded Concurrency"], "Avoid blocking I/O inside coroutines and wrap calls with timeouts.", &["references/asyncio_checklist.md"]),
        ("helm-chart-authoring", "Package Kubernetes manifests into reusable Helm v3 charts with schema-validated values", &["helm", "kubernetes", "k8s", "devops"], &["create helm chart", "package k8s app"], &["Chart Structure", "Values Schema"], "Include values.schema.json and validate with helm lint.", &["assets/Chart.yaml"]),
    ];

    for &(name, desc, tags, triggers, headings, body, resources) in curated {
        push_skill(name, desc, tags, triggers, headings, body, resources);
    }

    let categories: &[(&str, &[&str])] = &[
        (
            "devops",
            &[
                "kubernetes",
                "docker",
                "terraform",
                "ci",
                "argocd",
                "helm",
                "ansible",
                "linux",
                "prometheus",
                "grafana",
            ],
        ),
        (
            "security",
            &[
                "auth",
                "oauth2",
                "jwt",
                "tls",
                "rbac",
                "secrets",
                "owasp",
                "vault",
                "encryption",
                "audit",
            ],
        ),
        (
            "frontend",
            &[
                "react",
                "typescript",
                "css",
                "nextjs",
                "accessibility",
                "vite",
                "tailwind",
                "wasm",
                "dom",
                "ssr",
            ],
        ),
        (
            "backend",
            &[
                "api",
                "rest",
                "graphql",
                "grpc",
                "rust",
                "python",
                "node",
                "rate-limit",
                "webhooks",
                "queue",
            ],
        ),
        (
            "data",
            &[
                "bigquery",
                "snowflake",
                "kafka",
                "dbt",
                "spark",
                "clickhouse",
                "etl",
                "airflow",
                "parquet",
                "analytics",
            ],
        ),
        (
            "testing",
            &[
                "playwright",
                "pytest",
                "cargo-test",
                "fuzzing",
                "load-test",
                "mocking",
                "coverage",
                "contract",
                "snapshot",
                "ci",
            ],
        ),
        (
            "incident-response",
            &[
                "oncall",
                "triage",
                "runbook",
                "postmortem",
                "sentry",
                "datadog",
                "alerts",
                "outage",
                "heap",
                "latency",
            ],
        ),
        (
            "databases",
            &[
                "postgres", "mysql", "redis", "mongodb", "dynamodb", "sqlite", "index", "schema",
                "backup", "pooling",
            ],
        ),
        (
            "git",
            &[
                "git",
                "github",
                "gitlab",
                "branching",
                "rebase",
                "merge",
                "bisect",
                "hooks",
                "monorepo",
                "changelog",
            ],
        ),
        (
            "cloud",
            &[
                "aws",
                "gcp",
                "s3",
                "ec2",
                "lambda",
                "iam",
                "cloudflare",
                "vercel",
                "vpc",
                "cdn",
            ],
        ),
    ];
    let facets = [
        "playbook",
        "checklist",
        "troubleshooting",
        "patterns",
        "tuning",
        "hardening",
        "automation",
        "diagnostics",
        "architecture",
        "migration",
    ];

    let mut round = 0usize;
    'outer_skills: loop {
        for &(cat, topics) in categories {
            for &topic in topics {
                for &facet in &facets {
                    let name = if round == 0 {
                        format!("{cat}-{topic}-{facet}")
                    } else {
                        format!("{cat}-{topic}-{facet}-v{round}")
                    };
                    let desc = format!("Operational {facet} guide for {topic} in {cat} workflows");
                    if !push_skill(
                        &name,
                        &desc,
                        &[cat, topic, facet],
                        &[&format!("{topic} {facet}")],
                        &[&format!("{topic} Overview")],
                        &format!("Standard {cat} guidance for {topic} {facet} and reliability."),
                        &[&format!("references/{topic}.md")],
                    ) {
                        break 'outer_skills;
                    }
                }
            }
        }
        round += 1;
    }

    docs
}

fn mcp_queries() -> Vec<LabeledQuery> {
    vec![
        LabeledQuery {
            query: "github/create_pull_request",
            relevant_ids: &["github/create_pull_request"],
        },
        LabeledQuery {
            query: "kubernetes/get_pod_logs",
            relevant_ids: &["kubernetes/get_pod_logs"],
        },
        LabeledQuery {
            query: "create_refund",
            relevant_ids: &["stripe/create_refund"],
        },
        LabeledQuery {
            query: "rollback_deploy",
            relevant_ids: &["kubernetes/rollback_deployment"],
        },
        LabeledQuery {
            query: "explain_query",
            relevant_ids: &["postgres/explain_query_plan"],
        },
        LabeledQuery {
            query: "createPullRequest",
            relevant_ids: &["github/create_pull_request"],
        },
        LabeledQuery {
            query: "k8sPodLogs",
            relevant_ids: &["kubernetes/get_pod_logs"],
        },
        LabeledQuery {
            query: "mergePullRequest",
            relevant_ids: &["github/merge_pull_request"],
        },
        LabeledQuery {
            query: "scaleDeployment",
            relevant_ids: &["kubernetes/scale_deployment"],
        },
        LabeledQuery {
            query: "executeSqlQuery",
            relevant_ids: &["postgres/execute_sql_query"],
        },
        LabeledQuery {
            query: "how to create a pull request on github",
            relevant_ids: &["github/create_pull_request"],
        },
        LabeledQuery {
            query: "rollback failed kubernetes deployment",
            relevant_ids: &["kubernetes/rollback_deployment"],
        },
        LabeledQuery {
            query: "analyze slow sql queries in postgres",
            relevant_ids: &["postgres/get_slow_queries", "postgres/explain_query_plan"],
        },
        LabeledQuery {
            query: "post a message to a slack channel",
            relevant_ids: &["slack/send_message"],
        },
        LabeledQuery {
            query: "purge cdn cached files on cloudflare",
            relevant_ids: &["cloudflare/purge_cache"],
        },
        LabeledQuery {
            query: "send transactional email via sendgrid",
            relevant_ids: &["sendgrid/send_transactional_email"],
        },
        LabeledQuery {
            query: "invoke serverless lambda function",
            relevant_ids: &["aws_lambda/invoke_function"],
        },
        LabeledQuery {
            query: "apply terraform infrastructure plan",
            relevant_ids: &["terraform/apply_plan"],
        },
        LabeledQuery {
            query: "k8s pod logs",
            relevant_ids: &["kubernetes/get_pod_logs"],
        },
        LabeledQuery {
            query: "github create pr",
            relevant_ids: &["github/create_pull_request"],
        },
        LabeledQuery {
            query: "pg backup db",
            relevant_ids: &["postgres/backup_database"],
        },
        LabeledQuery {
            query: "github repo metadata",
            relevant_ids: &["github/get_repository"],
        },
        LabeledQuery {
            query: "auth0 oauth token",
            relevant_ids: &["auth0/create_user_token", "auth0/revoke_refresh_token"],
        },
        LabeledQuery {
            query: "github ci workflow runs",
            relevant_ids: &["github/list_workflow_runs", "github/trigger_workflow"],
        },
        LabeledQuery {
            query: "slack msg search",
            relevant_ids: &["slack/search_messages"],
        },
        LabeledQuery {
            query: "notion docs page",
            relevant_ids: &["notion/search_pages", "notion/create_page"],
        },
        LabeledQuery {
            query: "stripe billing invoice",
            relevant_ids: &["stripe/create_invoice", "stripe/list_invoices"],
        },
        LabeledQuery {
            query: "vercel env var",
            relevant_ids: &["vercel/set_environment_variable"],
        },
        LabeledQuery {
            query: "kubernets pod logs",
            relevant_ids: &["kubernetes/get_pod_logs"],
        },
        LabeledQuery {
            query: "postgrs slow queries",
            relevant_ids: &["postgres/get_slow_queries"],
        },
        LabeledQuery {
            query: "githb create pull request",
            relevant_ids: &["github/create_pull_request"],
        },
        LabeledQuery {
            query: "strpe refund",
            relevant_ids: &["stripe/create_refund"],
        },
        LabeledQuery {
            query: "postgres schema migratoin",
            relevant_ids: &["postgres/run_schema_migration"],
        },
        LabeledQuery {
            query: "gitlab merge request",
            relevant_ids: &["gitlab/create_merge_request", "gitlab/list_merge_requests"],
        },
        LabeledQuery {
            query: "aws s3 create bucket",
            relevant_ids: &["aws_s3/create_bucket"],
        },
        LabeledQuery {
            query: "gcp cloud storage create bucket",
            relevant_ids: &["gcp_storage/create_gcs_bucket"],
        },
    ]
}

fn skill_queries() -> Vec<LabeledQuery> {
    vec![
        LabeledQuery {
            query: "kubernetes-crashloop-triage",
            relevant_ids: &["kubernetes-crashloop-triage"],
        },
        LabeledQuery {
            query: "postgres-query-optimization",
            relevant_ids: &["postgres-query-optimization"],
        },
        LabeledQuery {
            query: "zero-downtime-schema",
            relevant_ids: &["zero-downtime-schema-migration"],
        },
        LabeledQuery {
            query: "terraform-state",
            relevant_ids: &["terraform-state-recovery"],
        },
        LabeledQuery {
            query: "oauth2PkceImplementation",
            relevant_ids: &["oauth2-pkce-implementation"],
        },
        LabeledQuery {
            query: "dockerMultiStageBuild",
            relevant_ids: &["docker-multi-stage-build"],
        },
        LabeledQuery {
            query: "redisCachingPatterns",
            relevant_ids: &["redis-caching-patterns"],
        },
        LabeledQuery {
            query: "how to debug kubernetes pod crashloopbackoff",
            relevant_ids: &["kubernetes-crashloop-triage"],
        },
        LabeledQuery {
            query: "how to run zero downtime database schema migration",
            relevant_ids: &["zero-downtime-schema-migration"],
        },
        LabeledQuery {
            query: "optimize slow sql queries in postgres",
            relevant_ids: &["postgres-query-optimization"],
        },
        LabeledQuery {
            query: "harden aws s3 bucket encryption and block public access",
            relevant_ids: &["aws-s3-bucket-security"],
        },
        LabeledQuery {
            query: "verify stripe webhook signatures idempotently",
            relevant_ids: &["stripe-webhook-idempotency"],
        },
        LabeledQuery {
            query: "fix flaky playwright end to end browser tests",
            relevant_ids: &["playwright-e2e-stabilization"],
        },
        LabeledQuery {
            query: "coordinate production outage incident response",
            relevant_ids: &["production-outage-runbook"],
        },
        LabeledQuery {
            query: "package kubernetes manifests into helm chart",
            relevant_ids: &["helm-chart-authoring"],
        },
        LabeledQuery {
            query: "k8s crashloop debugging",
            relevant_ids: &["kubernetes-crashloop-triage"],
        },
        LabeledQuery {
            query: "review pr checklist",
            relevant_ids: &["pull-request-review-checklist"],
        },
        LabeledQuery {
            query: "pg query tuning",
            relevant_ids: &["postgres-query-optimization"],
        },
        LabeledQuery {
            query: "github ci pipeline caching",
            relevant_ids: &["github-actions-ci-pipeline"],
        },
        LabeledQuery {
            query: "ts strict mode migration",
            relevant_ids: &["typescript-strict-migration"],
        },
        LabeledQuery {
            query: "py asyncio concurrency",
            relevant_ids: &["python-async-concurrency"],
        },
        LabeledQuery {
            query: "react perf profiling",
            relevant_ids: &["react-performance-profiling"],
        },
        LabeledQuery {
            query: "oauth auth pkce login",
            relevant_ids: &["oauth2-pkce-implementation"],
        },
        LabeledQuery {
            query: "kubernets crashloop triage",
            relevant_ids: &["kubernetes-crashloop-triage"],
        },
        LabeledQuery {
            query: "postgrs query optimization",
            relevant_ids: &["postgres-query-optimization"],
        },
        LabeledQuery {
            query: "zero downtime schema migratoin",
            relevant_ids: &["zero-downtime-schema-migration"],
        },
        LabeledQuery {
            query: "strpe webhook idempotency",
            relevant_ids: &["stripe-webhook-idempotency"],
        },
        LabeledQuery {
            query: "git interactive rbase",
            relevant_ids: &["git-interactive-rebase"],
        },
    ]
}

fn run_bench(specs: Vec<FieldSpec>, docs: &[IndexDocument], queries: &[LabeledQuery]) -> BenchRow {
    let t0 = Instant::now();
    let index = BM25FInvertedIndex::build(specs, docs);
    let build_ms = t0.elapsed().as_secs_f64() * 1000.0;

    if let Some(first) = queries.first() {
        let _ = index.search(first.query, 10);
    }

    let mut r1 = 0.0;
    let mut r3 = 0.0;
    let mut r5 = 0.0;
    let mut mrr = 0.0;
    let mut ndcg5 = 0.0;
    let mut latencies_ms = Vec::with_capacity(queries.len());

    for lq in queries {
        let q0 = Instant::now();
        let hits = index.search(lq.query, 10);
        latencies_ms.push(q0.elapsed().as_secs_f64() * 1000.0);

        let rel_set: HashSet<&str> = lq.relevant_ids.iter().copied().collect();
        if hits
            .first()
            .is_some_and(|h| rel_set.contains(h.id.as_str()))
        {
            r1 += 1.0;
        }
        if hits.iter().take(3).any(|h| rel_set.contains(h.id.as_str())) {
            r3 += 1.0;
        }
        if hits.iter().take(5).any(|h| rel_set.contains(h.id.as_str())) {
            r5 += 1.0;
        }
        if let Some(pos) = hits.iter().position(|h| rel_set.contains(h.id.as_str())) {
            mrr += 1.0 / (pos as f64 + 1.0);
        }

        let mut dcg = 0.0;
        for (i, hit) in hits.iter().take(5).enumerate() {
            if rel_set.contains(hit.id.as_str()) {
                dcg += 1.0 / ((i as f64) + 2.0).log2();
            }
        }
        let ideal_count = rel_set.len().min(5);
        let mut idcg = 0.0;
        for i in 0..ideal_count {
            idcg += 1.0 / ((i as f64) + 2.0).log2();
        }
        if idcg > 0.0 {
            ndcg5 += dcg / idcg;
        }
    }

    let n = queries.len() as f64;
    latencies_ms.sort_by(|a, b| a.total_cmp(b));
    let p50_idx = ((latencies_ms.len() as f64 * 0.50).ceil() as usize).saturating_sub(1);
    let p95_idx = ((latencies_ms.len() as f64 * 0.95).ceil() as usize).saturating_sub(1);

    BenchRow {
        corpus_size: docs.len(),
        r1: r1 / n,
        r3: r3 / n,
        r5: r5 / n,
        mrr: mrr / n,
        ndcg5: ndcg5 / n,
        build_ms,
        p50_ms: latencies_ms[p50_idx],
        p95_ms: latencies_ms[p95_idx],
    }
}

fn print_table(title: &str, rows: &[BenchRow]) {
    println!("\n=== {title} ===");
    println!(
        "{:>8} | {:>6} | {:>6} | {:>6} | {:>6} | {:>6} | {:>9} | {:>8} | {:>8}",
        "Docs", "R@1", "R@3", "R@5", "MRR", "NDCG@5", "Build(ms)", "p50(ms)", "p95(ms)"
    );
    println!("{}", "-".repeat(86));
    for r in rows {
        println!(
            "{:>8} | {:>6.3} | {:>6.3} | {:>6.3} | {:>6.3} | {:>6.3} | {:>9.2} | {:>8.3} | {:>8.3}",
            r.corpus_size, r.r1, r.r3, r.r5, r.mrr, r.ndcg5, r.build_ms, r.p50_ms, r.p95_ms
        );
    }
}

fn main() {
    let mcp_q = mcp_queries();
    let mcp_rows: Vec<BenchRow> = [200usize, 1000, 2000]
        .into_iter()
        .map(|n| {
            let docs = generate_mcp_tools(n);
            run_bench(tool_field_specs(), &docs, &mcp_q)
        })
        .collect();
    print_table("MCP Tools BM25F Benchmark", &mcp_rows);

    let skill_q = skill_queries();
    let skill_rows: Vec<BenchRow> = [200usize, 500, 1000]
        .into_iter()
        .map(|n| {
            let docs = generate_skills(n);
            run_bench(skill_field_specs(), &docs, &skill_q)
        })
        .collect();
    print_table("Skills BM25F Benchmark", &skill_rows);
}
