use std::collections::HashSet;
use std::time::Instant;

use anycli::search::{BM25FInvertedIndex, FieldSpec, IndexDocument};

struct LabeledQuery {
    query: &'static str,
    category: &'static str,
    relevant_ids: &'static [&'static str],
}

struct EvalMetrics {
    recall_at_1: f64,
    recall_at_3: f64,
    recall_at_5: f64,
    mrr: f64,
    ndcg_at_5: f64,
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
    let params_str = params.join(" ");
    IndexDocument {
        id: id.clone(),
        primary_name: id,
        fields: vec![
            tool.to_string(),
            server.to_string(),
            desc.to_string(),
            params_str,
        ],
    }
}

fn generate_mcp_tools_corpus() -> (Vec<IndexDocument>, usize) {
    let mut docs = Vec::with_capacity(1700);
    let mut seen_ids = HashSet::new();

    let mut push_tool = |server: &str, tool: &str, desc: &str, params: &[&str]| {
        let id = format!("{server}/{tool}");
        if seen_ids.insert(id) {
            docs.push(make_tool_doc(server, tool, desc, params));
        }
    };

    // High-fidelity curated tools for core benchmark servers
    let curated: &[(&str, &str, &str, &[&str])] = &[
        (
            "github",
            "create_pull_request",
            "Create a new pull request between branches in a GitHub repository",
            &["owner", "repo", "title", "head", "base", "body"],
        ),
        (
            "github",
            "list_pull_requests",
            "List open or closed pull requests for a GitHub repository",
            &["owner", "repo", "state", "sort"],
        ),
        (
            "github",
            "merge_pull_request",
            "Merge an approved GitHub pull request into the target branch",
            &["owner", "repo", "pull_number", "merge_method"],
        ),
        (
            "github",
            "get_pull_request_diff",
            "Fetch the unified diff and changed files for a GitHub pull request",
            &["owner", "repo", "pull_number"],
        ),
        (
            "github",
            "create_issue",
            "Open a new issue with labels and assignees in a GitHub repository",
            &["owner", "repo", "title", "body", "labels"],
        ),
        (
            "github",
            "list_issues",
            "List issues in a GitHub repository filtered by state or milestone",
            &["owner", "repo", "state", "assignee"],
        ),
        (
            "github",
            "trigger_workflow",
            "Dispatch a GitHub Actions CI workflow run on a branch or tag",
            &["owner", "repo", "workflow_id", "ref", "inputs"],
        ),
        (
            "github",
            "get_repository",
            "Retrieve metadata, visibility, and default branch for a GitHub repository",
            &["owner", "repo"],
        ),
        (
            "github",
            "search_code",
            "Search source code across GitHub repositories by filename or symbol",
            &["query", "org", "language"],
        ),
        (
            "github",
            "list_workflow_runs",
            "List recent GitHub Actions CI pipeline workflow executions",
            &["owner", "repo", "status", "branch"],
        ),
        (
            "gitlab",
            "create_merge_request",
            "Create a new merge request in a GitLab project repository",
            &["project_id", "source_branch", "target_branch", "title"],
        ),
        (
            "gitlab",
            "list_merge_requests",
            "List open merge requests for a GitLab project",
            &["project_id", "state"],
        ),
        (
            "gitlab",
            "trigger_pipeline",
            "Trigger a GitLab CI/CD pipeline execution on a branch",
            &["project_id", "ref", "variables"],
        ),
        (
            "kubernetes",
            "get_pod_logs",
            "Fetch stdout and stderr container logs from a Kubernetes pod",
            &["namespace", "pod_name", "container", "tail_lines"],
        ),
        (
            "kubernetes",
            "list_pods",
            "List running and pending pods inside a Kubernetes cluster namespace",
            &["namespace", "label_selector", "field_selector"],
        ),
        (
            "kubernetes",
            "describe_pod",
            "Inspect status, events, conditions, and containers of a Kubernetes pod",
            &["namespace", "pod_name"],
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
            "kubernetes",
            "list_deployments",
            "List deployments and rollout status in a Kubernetes namespace",
            &["namespace", "label_selector"],
        ),
        (
            "kubernetes",
            "apply_manifest",
            "Apply a YAML resource manifest to a Kubernetes cluster",
            &["namespace", "manifest_yaml", "dry_run"],
        ),
        (
            "kubernetes",
            "list_nodes",
            "List cluster worker nodes, capacity, and readiness conditions in Kubernetes",
            &["label_selector"],
        ),
        (
            "postgres",
            "execute_sql_query",
            "Execute a read or write SQL query against a Postgres database",
            &["connection_id", "sql", "params"],
        ),
        (
            "postgres",
            "get_slow_queries",
            "Analyze slow SQL queries using pg_stat_statements in Postgres",
            &["database", "min_duration_ms", "limit"],
        ),
        (
            "postgres",
            "explain_query_plan",
            "Run EXPLAIN ANALYZE on a Postgres SQL query to inspect execution plan",
            &["database", "sql", "buffers"],
        ),
        (
            "postgres",
            "list_tables",
            "List tables, row estimates, and sizes in a Postgres schema",
            &["database", "schema"],
        ),
        (
            "postgres",
            "run_schema_migration",
            "Apply pending SQL schema migration scripts in a Postgres database",
            &["database", "target_version", "dry_run"],
        ),
        (
            "postgres",
            "backup_database",
            "Create a logical pg_dump backup snapshot of a Postgres database",
            &["database", "destination", "compress"],
        ),
        (
            "stripe",
            "create_refund",
            "Issue a full or partial payment refund for a Stripe charge or payment intent",
            &["charge_id", "payment_intent_id", "amount", "reason"],
        ),
        (
            "stripe",
            "create_invoice",
            "Create a draft customer billing invoice in Stripe",
            &["customer_id", "currency", "auto_advance"],
        ),
        (
            "stripe",
            "list_invoices",
            "List billing invoices and payment statuses for a Stripe customer",
            &["customer_id", "status", "limit"],
        ),
        (
            "stripe",
            "create_payment_intent",
            "Create a Stripe payment intent to collect a customer card charge",
            &["amount", "currency", "customer_id"],
        ),
        (
            "stripe",
            "cancel_subscription",
            "Cancel an active recurring billing subscription in Stripe",
            &["subscription_id", "prorate"],
        ),
        (
            "aws_s3",
            "create_bucket",
            "Create a new Amazon AWS S3 object storage bucket with encryption",
            &["bucket_name", "region", "acl"],
        ),
        (
            "aws_s3",
            "put_object",
            "Upload a file or binary object into an AWS S3 storage bucket",
            &["bucket_name", "key", "body", "content_type"],
        ),
        (
            "aws_s3",
            "list_objects",
            "List object keys and sizes stored inside an AWS S3 bucket",
            &["bucket_name", "prefix", "max_keys"],
        ),
        (
            "aws_ec2",
            "launch_instance",
            "Launch a new virtual machine instance in AWS EC2",
            &["image_id", "instance_type", "subnet_id", "security_group"],
        ),
        (
            "aws_ec2",
            "list_instances",
            "List AWS EC2 compute instances and public IP addresses",
            &["region", "filters"],
        ),
        (
            "aws_iam",
            "create_role",
            "Create an AWS IAM role with an assume-role trust policy",
            &["role_name", "assume_role_policy"],
        ),
        (
            "aws_lambda",
            "invoke_function",
            "Invoke a serverless AWS Lambda function with a JSON payload",
            &["function_name", "payload", "invocation_type"],
        ),
        (
            "gcp_storage",
            "create_gcs_bucket",
            "Create a Google Cloud Storage bucket in a GCP project",
            &["project_id", "bucket_name", "location"],
        ),
        (
            "gcp_bigquery",
            "run_bigquery_sql",
            "Execute an analytical SQL query on Google BigQuery datasets",
            &["project_id", "query", "use_legacy_sql"],
        ),
        (
            "slack",
            "send_message",
            "Post a formatted message to a Slack channel or direct conversation",
            &["channel_id", "text", "thread_ts"],
        ),
        (
            "slack",
            "list_channels",
            "List public and private channels in a Slack workspace",
            &["types", "limit"],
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
            &["user_id", "audience", "scope"],
        ),
        (
            "auth0",
            "revoke_refresh_token",
            "Revoke an OAuth refresh token to terminate user authentication",
            &["token_id", "client_id"],
        ),
        (
            "datadog",
            "query_metrics",
            "Query time-series infrastructure and APM metrics in Datadog",
            &["query", "from_ts", "to_ts"],
        ),
        (
            "datadog",
            "search_logs",
            "Search application and service logs in Datadog log explorer",
            &["query", "indexes", "from", "to"],
        ),
        (
            "sentry",
            "list_issues",
            "List unresolved application error issues and stack traces in Sentry",
            &["organization", "project", "query"],
        ),
        (
            "sentry",
            "get_issue_events",
            "Retrieve error events and breadcrumbs for a Sentry issue",
            &["issue_id", "limit"],
        ),
        (
            "terraform",
            "apply_plan",
            "Apply an infrastructure-as-code Terraform execution plan",
            &["workspace", "plan_id", "auto_approve"],
        ),
        (
            "terraform",
            "list_state_resources",
            "List managed cloud resources in a Terraform state file",
            &["workspace"],
        ),
        (
            "docker",
            "build_image",
            "Build a container image from a Dockerfile and tag it",
            &["context_path", "dockerfile", "tag"],
        ),
        (
            "docker",
            "list_containers",
            "List running and stopped Docker containers on the host",
            &["all", "filters"],
        ),
        (
            "redis",
            "get_cache_key",
            "Read a cached value by key from a Redis in-memory store",
            &["key"],
        ),
        (
            "redis",
            "flush_cache_pattern",
            "Delete matching cache keys by pattern in Redis",
            &["pattern"],
        ),
        (
            "cloudflare",
            "purge_cache",
            "Purge CDN edge cached URLs or tags on Cloudflare",
            &["zone_id", "files", "purge_everything"],
        ),
        (
            "cloudflare",
            "create_dns_record",
            "Create a DNS A, CNAME, or TXT record in Cloudflare",
            &["zone_id", "record_type", "name", "content"],
        ),
        (
            "notion",
            "search_pages",
            "Search workspace documentation pages and databases in Notion",
            &["query", "filter_object"],
        ),
        (
            "notion",
            "create_page",
            "Create a new documentation page inside a Notion workspace",
            &["parent_id", "title", "content"],
        ),
        (
            "linear",
            "create_issue",
            "Create a new engineering task issue in a Linear team",
            &["team_id", "title", "description", "priority"],
        ),
        (
            "linear",
            "list_issues",
            "List active sprint issues and statuses in Linear",
            &["team_id", "state"],
        ),
        (
            "jira",
            "create_ticket",
            "Create a new Jira issue ticket with project key and summary",
            &["project_key", "issue_type", "summary"],
        ),
        (
            "jira",
            "search_jql",
            "Search Jira tickets using JQL query syntax",
            &["jql", "max_results"],
        ),
        (
            "vercel",
            "trigger_deployment",
            "Deploy a frontend web application preview or production build on Vercel",
            &["project_id", "git_ref", "target"],
        ),
        (
            "vercel",
            "set_environment_variable",
            "Configure an encrypted environment variable in a Vercel project",
            &["project_id", "key", "value", "target"],
        ),
        (
            "vault",
            "read_secret",
            "Read a secret credential from HashiCorp Vault KV engine",
            &["mount", "path", "version"],
        ),
        (
            "vault",
            "rotate_lease",
            "Rotate dynamic database credentials and renew a Vault lease",
            &["lease_id"],
        ),
        (
            "sendgrid",
            "send_transactional_email",
            "Send a transactional email message via SendGrid API",
            &["to_email", "subject", "html_body"],
        ),
        (
            "twilio",
            "send_sms_message",
            "Send an SMS text message to a phone number using Twilio",
            &["to_number", "from_number", "body"],
        ),
    ];

    for &(server, tool, desc, params) in curated {
        push_tool(server, tool, desc, params);
    }

    // 48 servers with domain-specific resources & standard CRUD + operational verbs
    let server_specs: &[(&str, &str, &[&str])] = &[
        (
            "github",
            "source code hosting and git collaboration",
            &[
                "branch",
                "commit",
                "release",
                "gist",
                "webhook",
                "collaborator",
                "tag",
                "runner",
            ],
        ),
        (
            "gitlab",
            "git repository and CI/CD platform",
            &[
                "project",
                "snippet",
                "runner",
                "environment",
                "release",
                "tag",
                "webhook",
                "milestone",
            ],
        ),
        (
            "kubernetes",
            "container orchestration cluster",
            &[
                "service",
                "namespace",
                "configmap",
                "secret",
                "ingress",
                "statefulset",
                "cronjob",
                "hpa",
            ],
        ),
        (
            "aws_s3",
            "Amazon S3 cloud object storage",
            &[
                "bucket_policy",
                "lifecycle_rule",
                "multipart_upload",
                "cors_config",
                "replication",
                "presigned_url",
                "versioning",
            ],
        ),
        (
            "aws_ec2",
            "Amazon EC2 virtual machine compute",
            &[
                "security_group",
                "volume",
                "snapshot",
                "key_pair",
                "elastic_ip",
                "vpc",
                "subnet",
            ],
        ),
        (
            "aws_iam",
            "AWS identity and access management",
            &[
                "user",
                "group",
                "policy",
                "access_key",
                "oidc_provider",
                "instance_profile",
                "permission_boundary",
            ],
        ),
        (
            "aws_lambda",
            "AWS serverless function compute",
            &[
                "function",
                "layer",
                "alias",
                "event_source_mapping",
                "concurrency",
                "function_url",
                "version",
            ],
        ),
        (
            "gcp_storage",
            "Google Cloud Storage buckets",
            &[
                "bucket",
                "object",
                "hmac_key",
                "notification",
                "retention_policy",
                "iam_binding",
                "signed_url",
            ],
        ),
        (
            "gcp_bigquery",
            "Google BigQuery data warehouse",
            &[
                "dataset",
                "table",
                "view",
                "routine",
                "scheduled_query",
                "reservation",
                "job",
            ],
        ),
        (
            "postgres",
            "PostgreSQL relational SQL database",
            &[
                "schema",
                "view",
                "sequence",
                "trigger",
                "extension",
                "replication_slot",
                "tablespace",
            ],
        ),
        (
            "redis",
            "Redis in-memory cache and data store",
            &[
                "hash_entry",
                "sorted_set",
                "stream",
                "pubsub_channel",
                "acl_user",
                "snapshot",
                "sentinel_master",
            ],
        ),
        (
            "stripe",
            "online payments and subscription billing",
            &[
                "customer",
                "subscription",
                "payout",
                "dispute",
                "product",
                "price",
                "coupon",
            ],
        ),
        (
            "linear",
            "engineering issue tracking and roadmaps",
            &[
                "cycle",
                "project",
                "label",
                "comment",
                "workflow_state",
                "roadmap",
                "attachment",
            ],
        ),
        (
            "jira",
            "agile project and ticket tracking",
            &[
                "sprint",
                "board",
                "epic",
                "comment",
                "worklog",
                "watcher",
                "transition",
            ],
        ),
        (
            "notion",
            "team documentation and knowledge base",
            &[
                "database",
                "block",
                "comment",
                "user",
                "property",
                "template",
                "workspace",
            ],
        ),
        (
            "slack",
            "team messaging and chat workspace",
            &[
                "thread",
                "reaction",
                "usergroup",
                "reminder",
                "bookmark",
                "file",
                "workflow_step",
            ],
        ),
        (
            "datadog",
            "infrastructure monitoring and APM observability",
            &[
                "dashboard",
                "monitor",
                "slo",
                "synthetic_test",
                "host",
                "downtime",
                "api_key",
            ],
        ),
        (
            "sentry",
            "application error tracking and performance",
            &[
                "project",
                "release",
                "alert_rule",
                "replay",
                "source_map",
                "team",
                "dsn",
            ],
        ),
        (
            "cloudflare",
            "edge CDN, DNS, and zero-trust workers",
            &[
                "worker",
                "kv_namespace",
                "r2_bucket",
                "firewall_rule",
                "page_rule",
                "tunnel",
                "certificate",
            ],
        ),
        (
            "terraform",
            "infrastructure as code provisioning",
            &[
                "workspace",
                "run",
                "state_version",
                "variable",
                "module",
                "policy_set",
                "agent_pool",
            ],
        ),
        (
            "docker",
            "container runtime and image registry",
            &[
                "image",
                "volume",
                "network",
                "compose_stack",
                "swarm_service",
                "secret",
                "registry_manifest",
            ],
        ),
        (
            "figma",
            "collaborative UI design and prototyping",
            &[
                "file",
                "component",
                "style",
                "comment",
                "version",
                "webhook",
                "team_library",
            ],
        ),
        (
            "vercel",
            "frontend cloud hosting and edge deployment",
            &[
                "project",
                "domain",
                "edge_config",
                "alias",
                "log_drain",
                "team_member",
                "check",
            ],
        ),
        (
            "supabase",
            "hosted Postgres backend and auth platform",
            &[
                "edge_function",
                "storage_bucket",
                "auth_user",
                "rls_policy",
                "branch",
                "migration",
                "secret",
            ],
        ),
        (
            "mongodb",
            "NoSQL document database cluster",
            &[
                "collection",
                "document",
                "index",
                "aggregation_pipeline",
                "atlas_cluster",
                "backup",
                "db_user",
            ],
        ),
        (
            "elasticsearch",
            "distributed full-text search and analytics",
            &[
                "index",
                "alias",
                "document",
                "ilm_policy",
                "ingest_pipeline",
                "snapshot",
                "shard_allocation",
            ],
        ),
        (
            "auth0",
            "identity authentication and OAuth2 provider",
            &[
                "user",
                "role",
                "permission",
                "application",
                "connection",
                "action",
                "organization",
            ],
        ),
        (
            "twilio",
            "programmable SMS, voice, and messaging",
            &[
                "call",
                "verify_service",
                "phone_number",
                "messaging_service",
                "conference",
                "recording",
                "webhook",
            ],
        ),
        (
            "sendgrid",
            "email delivery and marketing campaigns",
            &[
                "template",
                "suppression",
                "sender_identity",
                "api_key",
                "webhook_event",
                "contact_list",
                "domain_auth",
            ],
        ),
        (
            "circleci",
            "continuous integration and build pipelines",
            &[
                "pipeline", "workflow", "job", "context", "orb", "artifact", "schedule",
            ],
        ),
        (
            "vault",
            "HashiCorp secrets management and PKI",
            &[
                "policy",
                "auth_method",
                "pki_cert",
                "transit_key",
                "namespace",
                "token",
                "audit_device",
            ],
        ),
        (
            "prometheus",
            "time-series metrics scraping and alerting",
            &[
                "alert_rule",
                "target",
                "recording_rule",
                "silence",
                "snapshot",
                "tsdb_series",
                "label_values",
            ],
        ),
        (
            "grafana",
            "observability dashboards and alert visualization",
            &[
                "dashboard",
                "data_source",
                "folder",
                "alert_rule",
                "annotation",
                "playlist",
                "service_account",
            ],
        ),
        (
            "snowflake",
            "cloud analytical SQL data warehouse",
            &[
                "warehouse",
                "database",
                "stage",
                "pipe",
                "task",
                "stream",
                "role",
            ],
        ),
        (
            "pagerduty",
            "on-call incident management and escalation",
            &[
                "incident",
                "escalation_policy",
                "schedule",
                "service",
                "oncall_shift",
                "maintenance_window",
                "responder",
            ],
        ),
        (
            "okta",
            "enterprise SSO and workforce identity",
            &[
                "user",
                "group",
                "app_assignment",
                "mfa_factor",
                "policy_rule",
                "idp",
                "system_log",
            ],
        ),
        (
            "shopify",
            "ecommerce storefront and order management",
            &[
                "order",
                "product",
                "inventory_item",
                "fulfillment",
                "discount_code",
                "customer",
                "webhook",
            ],
        ),
        (
            "hubspot",
            "CRM contacts, deals, and marketing automation",
            &[
                "contact",
                "company",
                "deal",
                "ticket",
                "email_campaign",
                "pipeline",
                "owner",
            ],
        ),
        (
            "airtable",
            "spreadsheet-database bases and records",
            &[
                "base",
                "table",
                "record",
                "field",
                "view",
                "webhook",
                "collaborator",
            ],
        ),
        (
            "confluence",
            "enterprise wiki and technical documentation",
            &[
                "space",
                "page",
                "attachment",
                "comment",
                "label",
                "template",
                "restriction",
            ],
        ),
        (
            "asana",
            "work management tasks and project timelines",
            &[
                "task",
                "project",
                "section",
                "portfolio",
                "tag",
                "goal",
                "status_update",
            ],
        ),
        (
            "clickhouse",
            "columnar OLAP real-time analytics database",
            &[
                "table",
                "materialized_view",
                "query_log",
                "dictionary",
                "replica",
                "partition",
                "user",
            ],
        ),
        (
            "kafka",
            "distributed event streaming broker",
            &[
                "topic",
                "partition",
                "consumer_group",
                "acl",
                "schema_subject",
                "connector",
                "broker_config",
            ],
        ),
        (
            "dynamodb",
            "AWS serverless NoSQL key-value database",
            &[
                "table",
                "item",
                "global_index",
                "stream",
                "backup",
                "ttl_config",
                "contributor_insights",
            ],
        ),
        (
            "pinecone",
            "managed vector database for embeddings",
            &[
                "index",
                "vector",
                "namespace",
                "collection",
                "metadata_filter",
                "pod_config",
                "api_key",
            ],
        ),
        (
            "argocd",
            "declarative GitOps Kubernetes delivery",
            &[
                "application",
                "applicationset",
                "repository",
                "cluster",
                "project",
                "sync_window",
                "rollback",
            ],
        ),
        (
            "helm",
            "Kubernetes package charts and releases",
            &[
                "release",
                "chart",
                "repository",
                "values_override",
                "hook",
                "revision",
                "dependency",
            ],
        ),
        (
            "rabbitmq",
            "AMQP message queue broker",
            &[
                "queue",
                "exchange",
                "binding",
                "vhost",
                "policy",
                "shovel",
                "connection",
            ],
        ),
    ];

    let verbs = [
        ("list", "List all"),
        ("get", "Retrieve details for a specific"),
        ("create", "Create a new"),
        ("update", "Update configuration of an existing"),
        ("delete", "Delete or remove an existing"),
    ];

    for &(server, domain_desc, resources) in server_specs {
        for &res in resources {
            for &(verb, verb_desc) in &verbs {
                let tool = format!("{verb}_{res}");
                let desc = format!("{verb_desc} {res} resource in {server} ({domain_desc})");
                let p1 = format!("{res}_id");
                let params = [p1.as_str(), "workspace_or_region", "filter_options"];
                push_tool(server, &tool, &desc, &params);
            }
        }
    }

    (docs, server_specs.len())
}

fn generate_skills_corpus() -> Vec<IndexDocument> {
    let mut docs = Vec::with_capacity(550);
    let mut seen = HashSet::new();

    let mut push_skill = |name: &str,
                          desc: &str,
                          tags: &[&str],
                          triggers: &[&str],
                          headings: &[&str],
                          body: &str,
                          resources: &[&str]| {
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
    // High-signal curated skills for core benchmark evaluation
    let curated_skills: &[SkillSeed<'_>] = &[
        (
            "kubernetes-crashloop-triage",
            "Diagnose CrashLoopBackOff, OOMKilled, and failing Kubernetes pods using logs and events",
            &["kubernetes", "k8s", "devops", "debugging", "pods"],
            &["debug crashloopbackoff", "pod keeps restarting", "k8s pod logs"],
            &["Inspect Pod Events", "Fetch Container Logs", "Check Resource Limits"],
            "Run kubectl describe pod and inspect previous container logs to identify exit codes, missing secrets, or memory OOM kills.",
            &["scripts/triage_pod.sh", "references/exit_codes.md"],
        ),
        (
            "postgres-query-optimization",
            "Analyze slow PostgreSQL SQL queries with EXPLAIN ANALYZE and design composite indexes",
            &["postgres", "postgresql", "sql", "database", "performance"],
            &["optimize slow sql", "postgres query plan", "pg performance"],
            &["Capture EXPLAIN ANALYZE", "Identify Sequential Scans", "Index Selection"],
            "Inspect pg_stat_statements, eliminate full table sequential scans, and verify B-tree or GIN index selectivity.",
            &["scripts/top_slow_queries.sql"],
        ),
        (
            "zero-downtime-schema-migration",
            "Execute safe expand-and-contract database schema migrations without table locks",
            &["database", "migration", "postgres", "sql", "reliability"],
            &["safe schema migration", "add column without lock", "migrate database"],
            &["Expand Phase", "Backfill Batches", "Contract Phase"],
            "Always set lock_timeout, create indexes CONCURRENTLY, and separate column addition from NOT NULL constraint validation.",
            &["references/expand_contract.md"],
        ),
        (
            "oauth2-pkce-implementation",
            "Implement OAuth 2.1 Authorization Code flow with PKCE and secure token rotation",
            &["oauth2", "auth", "security", "authentication", "pkce"],
            &["add oauth login", "implement pkce", "auth token flow"],
            &["Code Verifier & Challenge", "State Parameter", "Token Refresh"],
            "Use S256 code challenge, validate redirect URIs strictly, and store refresh tokens encrypted at rest.",
            &["references/rfc7636.md"],
        ),
        (
            "github-actions-ci-pipeline",
            "Design fast, cached GitHub Actions CI workflows with matrix builds and security checks",
            &["ci", "github", "workflow", "pipeline", "devops"],
            &["setup ci pipeline", "github workflow", "speed up ci"],
            &["Dependency Caching", "Matrix Testing", "Artifact Upload"],
            "Configure concurrency cancellation, pin third-party actions by commit SHA, and cache cargo or npm dependencies.",
            &["assets/ci.yml"],
        ),
        (
            "pull-request-review-checklist",
            "Perform thorough code review on pull requests checking correctness, security, and tests",
            &["git", "pr", "code-review", "github"],
            &["review pull request", "check pr diff", "review pr"],
            &["Correctness & Edge Cases", "Security Audit", "Test Coverage"],
            "Verify error handling, boundary checks, backwards compatibility, and clear test assertions before approving.",
            &["references/checklist.md"],
        ),
        (
            "terraform-state-recovery",
            "Safely repair Terraform state drift, locked state files, and resource imports",
            &["terraform", "cloud", "devops", "iac"],
            &["fix terraform state", "import existing resource", "unlock state"],
            &["State Backup", "Targeted Import", "Drift Reconciliation"],
            "Back up remote state before running terraform state mv or terraform import, and verify plan output shows zero unintended destroys.",
            &["scripts/backup_state.sh"],
        ),
        (
            "aws-s3-bucket-security",
            "Harden Amazon S3 buckets with Block Public Access, KMS encryption, and least-privilege policies",
            &["aws", "s3", "security", "cloud"],
            &["secure s3 bucket", "s3 encryption", "block public s3"],
            &["Block Public Access", "Default KMS Encryption", "Bucket Policy Audit"],
            "Enforce TLS-only bucket policies, enable versioning, and configure access logging to a dedicated audit bucket.",
            &["assets/s3_policy.json"],
        ),
        (
            "react-performance-profiling",
            "Eliminate unnecessary React re-renders, bundle bloat, and hydration bottlenecks",
            &["frontend", "react", "performance", "javascript", "typescript"],
            &["speed up react app", "fix slow render", "frontend perf"],
            &["Flamegraph Profiling", "Memoization Boundaries", "Code Splitting"],
            "Measure with React DevTools Profiler before optimizing, isolate volatile state, and lazy-load heavy routes.",
            &["references/profiler_guide.md"],
        ),
        (
            "typescript-strict-migration",
            "Incrementally enable TypeScript strict mode across large JS/TS codebases",
            &["typescript", "ts", "javascript", "frontend", "backend"],
            &["migrate to strict ts", "fix ts errors", "typescript migration"],
            &["Per-Folder Tsconfig", "Nullability Guards", "Eliminate Any"],
            "Enable strictNullChecks first using project references and replace implicit any with explicit interfaces.",
            &["scripts/check_strict.sh"],
        ),
        (
            "stripe-webhook-idempotency",
            "Verify Stripe webhook signatures and process payment/invoice events idempotently",
            &["stripe", "payment", "billing", "backend", "webhooks"],
            &["handle stripe webhooks", "idempotent payment", "verify stripe signature"],
            &["Signature Verification", "Event Deduplication", "Retry Handling"],
            "Verify Stripe-Signature header using raw request body bytes and persist processed event IDs in a unique database column.",
            &["references/webhook_events.md"],
        ),
        (
            "playwright-e2e-stabilization",
            "Eliminate flaky Playwright end-to-end browser tests with auto-waiting locators",
            &["testing", "playwright", "e2e", "frontend"],
            &["fix flaky playwright test", "browser e2e testing"],
            &["Role-Based Locators", "Network Mocking", "Trace Viewer"],
            "Replace arbitrary sleep timeouts with web-first assertions and isolate test state per browser context.",
            &["scripts/trace_failures.sh"],
        ),
        (
            "production-outage-runbook",
            "Coordinate incident response triage, mitigation, and blameless postmortems during outages",
            &["incident-response", "sre", "oncall", "monitoring"],
            &["handle production outage", "incident triage", "sev1 runbook"],
            &["Mitigate Impact First", "Timeline Capture", "Postmortem Actions"],
            "Establish an incident commander, roll back recent deploys, communicate status updates every 15 minutes, and log metrics.",
            &["references/postmortem_template.md"],
        ),
        (
            "docker-multi-stage-build",
            "Create minimal, reproducible, non-root Docker container images using multi-stage builds",
            &["docker", "containers", "devops", "security"],
            &["shrink docker image", "optimize dockerfile", "multi stage build"],
            &["Builder Stage", "Distroless Runtime", "Layer Caching"],
            "Copy lockfiles before source code for layer caching, strip build toolchains in final stage, and run as non-root UID.",
            &["assets/Dockerfile.template"],
        ),
        (
            "redis-caching-patterns",
            "Design cache-aside, write-through, and TTL jitter strategies in Redis to prevent stampedes",
            &["redis", "databases", "caching", "backend", "performance"],
            &["prevent cache stampede", "redis cache design", "cache invalidation"],
            &["TTL Jitter", "Singleflight Locking", "Eviction Policies"],
            "Use probabilistic early expiration or distributed locks for hot keys and configure allkeys-lru with memory limits.",
            &["references/caching_patterns.md"],
        ),
        (
            "git-interactive-rebase",
            "Clean up commit history with interactive rebase, squash, and safe force-with-lease",
            &["git", "vcs", "workflow"],
            &["squash git commits", "rebase branch", "clean git history"],
            &["Interactive Rebase", "Conflict Resolution", "Safe Push"],
            "Never rewrite shared main history; always use git push --force-with-lease on feature branches.",
            &[],
        ),
        (
            "python-async-concurrency",
            "Structure high-throughput Python asyncio services with bounded semaphores and timeouts",
            &["python", "py", "backend", "async", "performance"],
            &["python asyncio patterns", "avoid blocking event loop"],
            &["TaskGroup Cancellation", "Bounded Concurrency", "Structured Timeouts"],
            "Avoid synchronous I/O inside coroutines, wrap external calls in asyncio.timeout, and close client pools cleanly.",
            &["references/asyncio_checklist.md"],
        ),
        (
            "helm-chart-authoring",
            "Package Kubernetes manifests into reusable Helm v3 charts with schema-validated values",
            &["helm", "kubernetes", "k8s", "devops"],
            &["create helm chart", "validate values.yaml", "package k8s app"],
            &["Chart Structure", "Values Schema", "Helm Test Hooks"],
            "Include values.schema.json, parameterize resource limits and probes, and lint charts with helm lint.",
            &["assets/Chart.yaml"],
        ),
    ];

    for &(name, desc, tags, triggers, headings, body, resources) in curated_skills {
        push_skill(name, desc, tags, triggers, headings, body, resources);
    }

    // Generate 510+ realistic skills across 10 engineering categories
    let categories: &[(&str, &[&str], &[&str])] = &[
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
            &[
                "pipeline",
                "deployment",
                "monitoring",
                "cluster",
                "automation",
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
            &["hardening", "scanning", "rotation", "policy", "compliance"],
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
            &["optimization", "layout", "components", "routing", "state"],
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
            &[
                "architecture",
                "idempotency",
                "concurrency",
                "resilience",
                "validation",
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
            &[
                "ingestion",
                "partitioning",
                "warehousing",
                "streaming",
                "quality",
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
            &[
                "harness",
                "assertions",
                "stabilization",
                "benchmarking",
                "fixtures",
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
            &[
                "mitigation",
                "escalation",
                "diagnostics",
                "root-cause",
                "recovery",
            ],
        ),
        (
            "databases",
            &[
                "postgres", "mysql", "redis", "mongodb", "dynamodb", "sqlite", "index", "schema",
                "backup", "pooling",
            ],
            &[
                "tuning",
                "replication",
                "sharding",
                "transactions",
                "queries",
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
            &["workflow", "review", "automation", "release", "history"],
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
            &[
                "networking",
                "serverless",
                "cost",
                "provisioning",
                "scaling",
            ],
        ),
    ];

    let aspects = [
        ("playbook", "Step-by-step operational playbook for"),
        (
            "checklist",
            "Production readiness verification checklist for",
        ),
        (
            "troubleshooting",
            "Systematic root-cause troubleshooting guide for",
        ),
        ("patterns", "Battle-tested engineering design patterns for"),
        (
            "tuning",
            "Performance tuning and bottleneck analysis guide for",
        ),
    ];

    for &(cat, topics, facets) in categories {
        for (ti, &topic) in topics.iter().enumerate() {
            for (ai, &(aspect, aspect_desc)) in aspects.iter().enumerate() {
                let facet = facets[(ti + ai) % facets.len()];
                let name = format!("{cat}-{topic}-{facet}-{aspect}");
                let desc = format!("{aspect_desc} {topic} {facet} workflows in {cat} environments");
                let tags = [cat, topic, facet, aspect];
                let t1 = format!("{topic} {facet}");
                let t2 = format!("{cat} {aspect}");
                let triggers = [t1.as_str(), t2.as_str()];
                let h1 = format!("{topic} {facet} Overview");
                let h2 = format!("Verification Steps for {topic}");
                let headings = [h1.as_str(), h2.as_str()];
                let body = format!(
                    "Apply standard {cat} best practices for {topic} {facet}. Validate observability signals, configuration boundaries, and rollback safety before applying changes."
                );
                let res_path = format!("references/{topic}_{aspect}.md");
                let resources = [res_path.as_str()];
                push_skill(&name, &desc, &tags, &triggers, &headings, &body, &resources);
            }
        }
    }

    docs
}

fn evaluate_suite(
    index: &BM25FInvertedIndex,
    build_ms: f64,
    queries: &[LabeledQuery],
) -> EvalMetrics {
    let mut r1 = 0.0;
    let mut r3 = 0.0;
    let mut r5 = 0.0;
    let mut mrr = 0.0;
    let mut ndcg5 = 0.0;
    let mut latencies_ms = Vec::with_capacity(queries.len());

    // Warmup pass
    if let Some(first) = queries.first() {
        let _ = index.search(first.query, 10);
    }

    for lq in queries {
        let t0 = Instant::now();
        let hits = index.search(lq.query, 10);
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        latencies_ms.push(elapsed_ms);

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
        } else {
            eprintln!(
                "  MISS@5 [{}] {:?} expected={:?} got={:?}",
                lq.category,
                lq.query,
                lq.relevant_ids,
                hits.iter()
                    .take(5)
                    .map(|h| (&h.id, h.score))
                    .collect::<Vec<_>>()
            );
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

    EvalMetrics {
        recall_at_1: r1 / n,
        recall_at_3: r3 / n,
        recall_at_5: r5 / n,
        mrr: mrr / n,
        ndcg_at_5: ndcg5 / n,
        build_ms,
        p50_ms: latencies_ms[p50_idx],
        p95_ms: latencies_ms[p95_idx],
    }
}

fn mcp_tool_queries() -> Vec<LabeledQuery> {
    vec![
        // 1. Exact & prefix identifiers
        LabeledQuery {
            query: "github/create_pull_request",
            category: "exact",
            relevant_ids: &["github/create_pull_request"],
        },
        LabeledQuery {
            query: "kubernetes/get_pod_logs",
            category: "exact",
            relevant_ids: &["kubernetes/get_pod_logs"],
        },
        LabeledQuery {
            query: "create_refund",
            category: "exact",
            relevant_ids: &["stripe/create_refund"],
        },
        LabeledQuery {
            query: "rollback_deploy",
            category: "prefix",
            relevant_ids: &["kubernetes/rollback_deployment"],
        },
        LabeledQuery {
            query: "explain_query",
            category: "prefix",
            relevant_ids: &["postgres/explain_query_plan"],
        },
        // 2. Identifier-style mismatches
        LabeledQuery {
            query: "createPullRequest",
            category: "camelCase",
            relevant_ids: &["github/create_pull_request"],
        },
        LabeledQuery {
            query: "k8sPodLogs",
            category: "camelCase",
            relevant_ids: &["kubernetes/get_pod_logs"],
        },
        LabeledQuery {
            query: "mergePullRequest",
            category: "camelCase",
            relevant_ids: &["github/merge_pull_request"],
        },
        LabeledQuery {
            query: "scaleDeployment",
            category: "camelCase",
            relevant_ids: &["kubernetes/scale_deployment"],
        },
        LabeledQuery {
            query: "executeSqlQuery",
            category: "camelCase",
            relevant_ids: &["postgres/execute_sql_query"],
        },
        // 3. Natural-language agent intents
        LabeledQuery {
            query: "how to create a pull request on github",
            category: "nl_intent",
            relevant_ids: &["github/create_pull_request"],
        },
        LabeledQuery {
            query: "rollback failed kubernetes deployment",
            category: "nl_intent",
            relevant_ids: &["kubernetes/rollback_deployment"],
        },
        LabeledQuery {
            query: "analyze slow sql queries in postgres",
            category: "nl_intent",
            relevant_ids: &["postgres/get_slow_queries", "postgres/explain_query_plan"],
        },
        LabeledQuery {
            query: "post a message to a slack channel",
            category: "nl_intent",
            relevant_ids: &["slack/send_message"],
        },
        LabeledQuery {
            query: "purge cdn cached files on cloudflare",
            category: "nl_intent",
            relevant_ids: &["cloudflare/purge_cache"],
        },
        LabeledQuery {
            query: "send transactional email via sendgrid",
            category: "nl_intent",
            relevant_ids: &["sendgrid/send_transactional_email"],
        },
        LabeledQuery {
            query: "invoke serverless lambda function",
            category: "nl_intent",
            relevant_ids: &["aws_lambda/invoke_function"],
        },
        LabeledQuery {
            query: "apply terraform infrastructure plan",
            category: "nl_intent",
            relevant_ids: &["terraform/apply_plan"],
        },
        // 4. Developer synonyms & abbreviations
        LabeledQuery {
            query: "k8s pod logs",
            category: "synonym",
            relevant_ids: &["kubernetes/get_pod_logs"],
        },
        LabeledQuery {
            query: "github create pr",
            category: "synonym",
            relevant_ids: &["github/create_pull_request"],
        },
        LabeledQuery {
            query: "pg backup db",
            category: "synonym",
            relevant_ids: &["postgres/backup_database"],
        },
        LabeledQuery {
            query: "github repo metadata",
            category: "synonym",
            relevant_ids: &["github/get_repository"],
        },
        LabeledQuery {
            query: "auth0 oauth token",
            category: "synonym",
            relevant_ids: &["auth0/create_user_token", "auth0/revoke_refresh_token"],
        },
        LabeledQuery {
            query: "github ci workflow runs",
            category: "synonym",
            relevant_ids: &["github/list_workflow_runs", "github/trigger_workflow"],
        },
        LabeledQuery {
            query: "slack msg search",
            category: "synonym",
            relevant_ids: &["slack/search_messages"],
        },
        LabeledQuery {
            query: "notion docs page",
            category: "synonym",
            relevant_ids: &["notion/search_pages", "notion/create_page"],
        },
        LabeledQuery {
            query: "stripe billing invoice",
            category: "synonym",
            relevant_ids: &["stripe/create_invoice", "stripe/list_invoices"],
        },
        LabeledQuery {
            query: "vercel env var",
            category: "synonym",
            relevant_ids: &["vercel/set_environment_variable"],
        },
        // 5. Typos & misspellings (Damerau-Levenshtein)
        LabeledQuery {
            query: "kubernets pod logs",
            category: "typo",
            relevant_ids: &["kubernetes/get_pod_logs"],
        },
        LabeledQuery {
            query: "postgrs slow queries",
            category: "typo",
            relevant_ids: &["postgres/get_slow_queries"],
        },
        LabeledQuery {
            query: "githb create pull request",
            category: "typo",
            relevant_ids: &["github/create_pull_request"],
        },
        LabeledQuery {
            query: "strpe refund",
            category: "typo",
            relevant_ids: &["stripe/create_refund"],
        },
        LabeledQuery {
            query: "postgres schema migratoin",
            category: "typo",
            relevant_ids: &["postgres/run_schema_migration"],
        },
        // 6. Disambiguation across similar servers
        LabeledQuery {
            query: "gitlab merge request",
            category: "disambig",
            relevant_ids: &["gitlab/create_merge_request", "gitlab/list_merge_requests"],
        },
        LabeledQuery {
            query: "aws s3 create bucket",
            category: "disambig",
            relevant_ids: &["aws_s3/create_bucket"],
        },
        LabeledQuery {
            query: "gcp cloud storage create bucket",
            category: "disambig",
            relevant_ids: &["gcp_storage/create_gcs_bucket"],
        },
    ]
}

fn skill_queries() -> Vec<LabeledQuery> {
    vec![
        // 1. Exact & prefix identifiers
        LabeledQuery {
            query: "kubernetes-crashloop-triage",
            category: "exact",
            relevant_ids: &["kubernetes-crashloop-triage"],
        },
        LabeledQuery {
            query: "postgres-query-optimization",
            category: "exact",
            relevant_ids: &["postgres-query-optimization"],
        },
        LabeledQuery {
            query: "zero-downtime-schema",
            category: "prefix",
            relevant_ids: &["zero-downtime-schema-migration"],
        },
        LabeledQuery {
            query: "terraform-state",
            category: "prefix",
            relevant_ids: &["terraform-state-recovery"],
        },
        // 2. Identifier-style mismatches
        LabeledQuery {
            query: "oauth2PkceImplementation",
            category: "camelCase",
            relevant_ids: &["oauth2-pkce-implementation"],
        },
        LabeledQuery {
            query: "dockerMultiStageBuild",
            category: "camelCase",
            relevant_ids: &["docker-multi-stage-build"],
        },
        LabeledQuery {
            query: "redisCachingPatterns",
            category: "camelCase",
            relevant_ids: &["redis-caching-patterns"],
        },
        // 3. Natural-language agent intents
        LabeledQuery {
            query: "how to debug kubernetes pod crashloopbackoff",
            category: "nl_intent",
            relevant_ids: &["kubernetes-crashloop-triage"],
        },
        LabeledQuery {
            query: "how to run zero downtime database schema migration",
            category: "nl_intent",
            relevant_ids: &["zero-downtime-schema-migration"],
        },
        LabeledQuery {
            query: "optimize slow sql queries in postgres",
            category: "nl_intent",
            relevant_ids: &["postgres-query-optimization"],
        },
        LabeledQuery {
            query: "harden aws s3 bucket encryption and block public access",
            category: "nl_intent",
            relevant_ids: &["aws-s3-bucket-security"],
        },
        LabeledQuery {
            query: "verify stripe webhook signatures idempotently",
            category: "nl_intent",
            relevant_ids: &["stripe-webhook-idempotency"],
        },
        LabeledQuery {
            query: "fix flaky playwright end to end browser tests",
            category: "nl_intent",
            relevant_ids: &["playwright-e2e-stabilization"],
        },
        LabeledQuery {
            query: "coordinate production outage incident response",
            category: "nl_intent",
            relevant_ids: &["production-outage-runbook"],
        },
        LabeledQuery {
            query: "package kubernetes manifests into helm chart",
            category: "nl_intent",
            relevant_ids: &["helm-chart-authoring"],
        },
        // 4. Developer synonyms & abbreviations
        LabeledQuery {
            query: "k8s crashloop debugging",
            category: "synonym",
            relevant_ids: &["kubernetes-crashloop-triage"],
        },
        LabeledQuery {
            query: "review pr checklist",
            category: "synonym",
            relevant_ids: &["pull-request-review-checklist"],
        },
        LabeledQuery {
            query: "pg query tuning",
            category: "synonym",
            relevant_ids: &["postgres-query-optimization"],
        },
        LabeledQuery {
            query: "github ci pipeline caching",
            category: "synonym",
            relevant_ids: &["github-actions-ci-pipeline"],
        },
        LabeledQuery {
            query: "ts strict mode migration",
            category: "synonym",
            relevant_ids: &["typescript-strict-migration"],
        },
        LabeledQuery {
            query: "py asyncio concurrency",
            category: "synonym",
            relevant_ids: &["python-async-concurrency"],
        },
        LabeledQuery {
            query: "react perf profiling",
            category: "synonym",
            relevant_ids: &["react-performance-profiling"],
        },
        LabeledQuery {
            query: "oauth auth pkce login",
            category: "synonym",
            relevant_ids: &["oauth2-pkce-implementation"],
        },
        // 5. Typos & misspellings
        LabeledQuery {
            query: "kubernets crashloop triage",
            category: "typo",
            relevant_ids: &["kubernetes-crashloop-triage"],
        },
        LabeledQuery {
            query: "postgrs query optimization",
            category: "typo",
            relevant_ids: &["postgres-query-optimization"],
        },
        LabeledQuery {
            query: "zero downtime schema migratoin",
            category: "typo",
            relevant_ids: &["zero-downtime-schema-migration"],
        },
        LabeledQuery {
            query: "strpe webhook idempotency",
            category: "typo",
            relevant_ids: &["stripe-webhook-idempotency"],
        },
        LabeledQuery {
            query: "git interactive rbase",
            category: "typo",
            relevant_ids: &["git-interactive-rebase"],
        },
    ]
}

fn negative_gibberish_queries() -> &'static [&'static str] {
    &[
        "zxqvbnm qwertyuiop asdfghjkl",
        "xjklmnpq rstwvyz",
        "qqqqq zzzzz xxxxx",
        "blargflarg snazzlefritz",
        "the zxqvbnm for qwertyuiop",
        "plmokn ijbuhv ygvtfc",
        "mnbvcxz lkjhgfdsa",
        "kjhfgd wytruq zmxncb",
    ]
}

#[test]
fn test_mcp_tools_scale_and_relevance() {
    let (tools, server_count) = generate_mcp_tools_corpus();
    assert!(
        tools.len() >= 1500,
        "expected >= 1500 tools, got {}",
        tools.len()
    );
    assert!(
        server_count >= 45,
        "expected >= 45 servers, got {}",
        server_count
    );

    let t0 = Instant::now();
    let index = BM25FInvertedIndex::build(tool_field_specs(), &tools);
    let build_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(index.len(), tools.len());

    let queries = mcp_tool_queries();
    assert!(queries.len() >= 30);

    let metrics = evaluate_suite(&index, build_ms, &queries);
    eprintln!(
        "[MCP Tools N={}] build={:.2}ms R@1={:.3} R@3={:.3} R@5={:.3} MRR={:.3} NDCG@5={:.3} p50={:.3}ms p95={:.3}ms",
        tools.len(),
        metrics.build_ms,
        metrics.recall_at_1,
        metrics.recall_at_3,
        metrics.recall_at_5,
        metrics.mrr,
        metrics.ndcg_at_5,
        metrics.p50_ms,
        metrics.p95_ms
    );

    assert!(metrics.mrr >= 0.85, "MCP MRR too low: {:.3}", metrics.mrr);
    assert!(
        metrics.recall_at_3 >= 0.92,
        "MCP Recall@3 too low: {:.3}",
        metrics.recall_at_3
    );
    assert!(
        metrics.recall_at_5 >= 0.96,
        "MCP Recall@5 too low: {:.3}",
        metrics.recall_at_5
    );
    assert!(
        metrics.ndcg_at_5 >= 0.85,
        "MCP NDCG@5 too low: {:.3}",
        metrics.ndcg_at_5
    );
    assert!(
        metrics.p95_ms < 15.0,
        "MCP p95 latency too high: {:.3}ms",
        metrics.p95_ms
    );

    for &neg in negative_gibberish_queries() {
        let hits = index.search(neg, 5);
        assert!(
            hits.is_empty(),
            "expected 0 false positives for negative query {:?}, got {:?}",
            neg,
            hits
        );
    }
}

#[test]
fn test_skills_scale_and_relevance() {
    let skills = generate_skills_corpus();
    assert!(
        skills.len() >= 500,
        "expected >= 500 skills, got {}",
        skills.len()
    );

    let t0 = Instant::now();
    let index = BM25FInvertedIndex::build(skill_field_specs(), &skills);
    let build_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(index.len(), skills.len());

    let queries = skill_queries();
    assert!(queries.len() >= 25);

    let metrics = evaluate_suite(&index, build_ms, &queries);
    eprintln!(
        "[Skills N={}] build={:.2}ms R@1={:.3} R@3={:.3} R@5={:.3} MRR={:.3} NDCG@5={:.3} p50={:.3}ms p95={:.3}ms",
        skills.len(),
        metrics.build_ms,
        metrics.recall_at_1,
        metrics.recall_at_3,
        metrics.recall_at_5,
        metrics.mrr,
        metrics.ndcg_at_5,
        metrics.p50_ms,
        metrics.p95_ms
    );

    assert!(metrics.mrr >= 0.85, "Skill MRR too low: {:.3}", metrics.mrr);
    assert!(
        metrics.recall_at_3 >= 0.92,
        "Skill Recall@3 too low: {:.3}",
        metrics.recall_at_3
    );
    assert!(
        metrics.recall_at_5 >= 0.96,
        "Skill Recall@5 too low: {:.3}",
        metrics.recall_at_5
    );
    assert!(
        metrics.ndcg_at_5 >= 0.85,
        "Skill NDCG@5 too low: {:.3}",
        metrics.ndcg_at_5
    );
    assert!(
        metrics.p95_ms < 15.0,
        "Skill p95 latency too high: {:.3}ms",
        metrics.p95_ms
    );

    for &neg in negative_gibberish_queries() {
        let hits = index.search(neg, 5);
        assert!(
            hits.is_empty(),
            "expected 0 false positives for negative query {:?}, got {:?}",
            neg,
            hits
        );
    }
}
