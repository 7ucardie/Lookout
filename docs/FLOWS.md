# Lookout: flows

How Lookout looks at your other computers and clusters, alone and inside
[Patina](https://github.com/7ucardie/Patina). The diagrams are [Mermaid](https://mermaid.js.org).

## Adding a target

```mermaid
flowchart TD
    A["+ : a computer (ssh), a cluster (kubectl),<br/>ECS (aws), Container Apps, Cloud Run, STACKIT"] --> B{"Its tool on this Mac?"}
    B -- "no" --> C["Says so, with brew install …"]
    B -- "yes" --> D["Add and Connect"]
    D --> E["A session of its own:<br/>asks its first view once"]
```

## Looking

```mermaid
flowchart TD
    A["The view on screen"] --> B["Its session asks every 5 s;<br/>off screen it idles"]
    B --> C{"Answer"}
    C -- "a table" --> D["Shown, sorted, searched;<br/>All connected merges them"]
    C -- "refused" --> E["Which layer refused:<br/>your role, an SCP or RCP, Azure Policy,<br/>org policy, VPC-SC, RBAC"]
    C -- "a CLI missing on the server" --> F["cargo install … for that app"]
    C -- "a tool missing here" --> G["brew install …"]
    D --> H["Alerts: a notification for new ones"]
    D --> I["Disk: when it will be full"]
    D --> J["A pod: its logs and events"]
```

## In Patina's AI mode

```mermaid
flowchart LR
    A["Your AI tool"] --> B["patina mcp"]
    B -- "only with 'remote' ticked" --> C["remote_targets,<br/>remote_view"]
    C --> D["lookout-cli: the same read-only commands"]
```
