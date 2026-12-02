# Host agents with Coder

lemon8s can host each person's AI agent on the cluster, with the sandbox it works in, so the agent's calls to a model go only to your own engines. [Coder](https://coder.com), an open-source platform for development workspaces, runs the sandboxes: each person gets a workspace, a pod with [Claude Code](https://code.claude.com) and a home folder that stays across restarts, which they open in the browser or over SSH. Claude Code sends every request to the lemon8s gateway, with the person's own key, and the gateway sends it to the engine for that key's tags. The files are in [deploy/coder](../../deploy/coder).

## What it gives a team

```mermaid
flowchart LR
  person["A person, in the browser or with coder ssh"] --> coder["Coder"]
  coder -->|"starts and connects to"| workspace["Their workspace in the agents namespace: Claude Code, non-root, no Kubernetes token"]
  workspace -->|"HTTPS, with their key"| gateway["lemon8s gateway"]
  gateway --> lemonade["Lemonade and its engines"]
  workspace -.-x|"blocked"| other["The internet, Lemonade directly, other pods"]
```

- **An agent per person, on the cluster:** each workspace runs under restricted Pod Security, as uid 1000, with no capabilities, no Kubernetes API token, and limits of 2 CPUs and 2 GiB of memory.
- **Their own key and tags:** the agent reaches models only through the gateway, with the person's key, so each conversation stays on the engine for its tags, as the [gateway](lemonade-on-kubernetes.md#give-each-person-a-key-through-the-gateway) does for any app.
- **A closed network:** a NetworkPolicy lets workspaces reach cluster DNS, Coder, and the gateway, and nothing else, not even Lemonade directly. Nothing reaches into a workspace except through Coder.

## Before you start

- lemon8s with the gateway, installed as the playbook's [Give each person a key](lemonade-on-kubernetes.md#give-each-person-a-key-through-the-gateway) says, in the `lemonade` namespace with the release name `lemonade`, so workspaces reach the gateway at `lemonade.lemonade.svc`, a name its certificate holds.
- An engine for the agents, serving a model that calls tools well, for exactly the tags of the keys you'll give people; for keys with no tags, as below, an engine with `tags: []`. Claude Code's first request holds about 9,500 tokens of its own instructions and tools, so give the engine a `ctxSize` of 32,768 or more. Since the gateway turns prompt caching off, the engine processes those tokens, and the whole conversation, again at every turn.
- Docker, to build the workspace's image, or on Windows, Rancher Desktop's `nerdctl`, and [Coder's CLI](https://coder.com/docs/install/cli), version 2.40.0.

## Install

Run these from your clone of lemon8s; on Windows, in Git Bash.

1. Build the workspace's image and load it into K3s. Claude Code's license doesn't allow others to redistribute it, so lemon8s publishes no image with it: the [Dockerfile](../../deploy/coder/claude-code/Dockerfile) downloads Claude Code from npm and checks its SHA-256 when you build.

   ```bash
   docker build -t lemon8s-claude-code:2.1.334 deploy/coder/claude-code
   docker save lemon8s-claude-code:2.1.334 | sudo k3s ctr images import -
   ```

   On other distributions, load it as the gateway's [step 1](lemonade-on-kubernetes.md#give-each-person-a-key-through-the-gateway) shows for each. On Windows, build it in Rancher Desktop instead: `nerdctl --namespace k8s.io build -t lemon8s-claude-code:2.1.334 deploy/coder/claude-code`.

2. Install PostgreSQL, the `agents` namespace with its NetworkPolicy, and Coder, which may make workspaces only in `agents`:

   ```bash
   kubectl create namespace coder
   kubectl label namespace coder pod-security.kubernetes.io/enforce=restricted
   password=$(openssl rand -hex 16)
   kubectl -n coder create secret generic coder-db --from-literal=password="$password" --from-literal=url="postgres://coder:$password@postgres:5432/coder?sslmode=disable"
   kubectl apply -f deploy/coder/postgres.yaml -f deploy/coder/agents.yaml
   helm install coder coder --repo https://helm.coder.com/v2 --version 2.40.0 --namespace coder -f deploy/coder/values.yaml
   kubectl -n coder rollout status deploy/coder
   ```

   [postgres.yaml](../../deploy/coder/postgres.yaml) is one PostgreSQL pod with a 1 GiB volume, for trying it out. For a team, use a managed database or one run by an operator such as [CloudNativePG](https://cloudnative-pg.io), with backups, and put its address in the `coder-db` Secret's `url`.

3. Let workspaces trust the gateway's certificate. When the certificate changes, as the playbook's step 3 says, replace this ConfigMap and restart the workspaces:

   ```bash
   kubectl -n lemonade get secret lemonade-gateway-tls -o jsonpath='{.data.ca\.crt}' | base64 -d > lemon8s-ca.pem
   kubectl -n agents create configmap lemon8s-ca --from-file=ca.crt=lemon8s-ca.pem
   ```

4. Open Coder, create its first user, who administers it, and push the template, with the model's name in `models` and its engine's `ctxSize`:

   ```bash
   kubectl -n coder port-forward svc/coder 8080:80 >/dev/null &
   coder login http://localhost:8080
   coder templates push claude-code -d deploy/coder/template --variable model=<model> --variable context_tokens=<its engine's ctxSize> --yes
   ```

   Claude Code doesn't know a local model's context: without `context_tokens`, it assumes 1,000,000 tokens.

Coder's dashboard is then at <http://localhost:8080>. To reach it from another computer, forward the port over SSH, as the playbook's [Reach it from another computer](lemonade-on-kubernetes.md#reach-it-from-another-computer) does. To serve it to a team, give Coder an HTTPS address of its own, as Coder's [Kubernetes guide](https://coder.com/docs/install/kubernetes) shows.

## Give a person an agent

1. Add them in Coder's dashboard, under **Admin settings**, **Users**, or with `coder users create --username ana --email ana@example.com`.
2. Give them a lemon8s User, as in the playbook's [gateway steps](lemonade-on-kubernetes.md#give-each-person-a-key-through-the-gateway), then, with `operator.json` from those steps, issue their key straight into the Secret their workspaces read, named for their Coder username, so it's never shown:

   ```bash
   kubectl -n agents create secret generic lemon8s-key-ana --from-literal=key="$(KUBECONFIG=operator.json ./lemon8s -n lemonade session create --user ana --expires 30d)"
   ```

   Add `--label` with tags to give the key tags, as long as an engine serves the template's model for exactly those tags.
3. They create a workspace from the `claude-code` template, in the dashboard or with `coder create --template claude-code <name>`.

A key lasts at most `sessions.maxLifetimeDays`, 30 days by default. To give them a new one, delete their Secret, issue a key into it again, and restart their workspaces. To take an agent's access away, close its key, then delete the Secret:

```bash
kubectl -n agents get secret lemon8s-key-ana -o jsonpath='{.data.key}' | base64 -d | KUBECONFIG=operator.json ./lemon8s -n lemonade session close
kubectl -n agents delete secret lemon8s-key-ana
```

## Open Claude Code

- **In the browser:** the workspace's **Claude Code** button opens it in a terminal in the browser, and **Terminal** opens a shell.
- **From a terminal:** `coder ssh -t <workspace> -- claude`, or `coder ssh <workspace>` and then `claude`. A question for one answer: `coder ssh <workspace> -- 'claude -p "<question>"'`.
- **The first time,** Claude Code asks for a text style, shows its security notes, and asks whether you trust the folder. In the home folder, the answer lasts only that session; in a project's folder, Claude Code keeps it.
- **Code in and out:** workspaces can't reach the internet, so they can't clone from GitHub. Copy a folder in with `tar -c -C <folder> . | coder ssh <workspace> -- 'mkdir -p project && tar -x -C project'`, and back out with `coder ssh <workspace> -- 'tar -c -C project .' | tar -x -C <folder>`. To let workspaces reach a Git server of your own, add its address to the egress of the NetworkPolicy in [agents.yaml](../../deploy/coder/agents.yaml).

## Add another agent

An agent is an image and the variables that point it at the gateway. Build its image as [deploy/coder/claude-code](../../deploy/coder/claude-code/Dockerfile) does, with a user whose uid is 1000 and whose home is `/home/coder`. An agent that speaks OpenAI's API takes the gateway's `/v1/chat/completions` or `/v1/responses` at `https://lemonade.lemonade.svc:13308/v1`, with the key from the same Secret, and the CA from `/etc/lemon8s/ca.crt` the way that agent takes one, for the gateway only. Then either:

- **A template of its own:** copy [deploy/coder/template](../../deploy/coder/template) with the new image and variables, and push it under another name; each person picks one when they create a workspace.
- **One image with both:** build an image with both agents, and add a `coder_app` for the new one to the template, beside Claude Code's.

Coder's registry modules that install an agent when the workspace starts need the internet, which workspaces can't reach, so build agents into the image instead.

## Risks

- **Anthropic doesn't support it:** Claude Code's documentation says that Anthropic [doesn't support routing Claude Code to non-Claude models through any gateway](https://code.claude.com/docs/en/llm-gateway), which is what this does. A new release of Claude Code may send or expect something that breaks it, so the image pins one release, 2.1.334, and moves to another only when you change it.
- **Anthropic's terms set conditions:** Anthropic's [Legal and compliance](https://code.claude.com/docs/en/legal-and-compliance) page sets conditions for running Claude Code in hosted sandboxes or other agent infrastructure, such as running the binary unmodified, as the Dockerfile does. Check that your use meets them before you offer it to your team.
- **Agents share the host's kernel:** workspaces are plain containers, without root or capabilities, so a kernel exploit could escape one. They don't run in a user namespace either: the Terraform Kubernetes provider can't set `hostUsers: false` yet ([hashicorp/terraform-provider-kubernetes#2818](https://github.com/hashicorp/terraform-provider-kubernetes/issues/2818)).
- **The person's key sits in the workspace's environment:** the agent, and anything it runs, can read it and use it from the workspace, though only to reach the gateway with that key's tags. Anyone who can read Secrets in `agents` can read every person's key, and so can Coder's owners, who can open anyone's workspace unless `CODER_DISABLE_OWNER_WORKSPACE_ACCESS` is set. Coder's own token for the workspace is in its environment too; the template limits it, so it can't fetch the person's Git SSH key or tokens from Coder.
- **A closed key's current answer finishes:** closing a key refuses its new requests at once, but an answer already streaming runs to its end, as the playbook's gateway section says.
- **The home folder's size isn't enforced** on K3s's default storage, as for Lemonade's models, so an agent can fill the host's disk.

## Uninstall

`helm -n coder uninstall coder`, then `kubectl delete namespace coder agents`, removes Coder, its database, and every workspace, with their volumes, keys, and CA. The keys still work at the gateway until you close them, or delete their Users.

## Troubleshooting

**A workspace never connects.** `kubectl -n agents describe pod` shows why. `CreateContainerConfigError`, with `secret "lemon8s-key-<name>" not found` among its events, means the person has no key yet: issue one, as in [Give a person an agent](#give-a-person-an-agent). `ErrImagePull` or `ImagePullBackOff` means the image isn't on the node: load it, as in the install's step 1.

**Claude Code says "SSL certificate verification failed".** The `lemon8s-ca` ConfigMap is missing or holds an old certificate. Create it again, as in the install's step 3, and restart the workspace.

**Claude Code says "There's an issue with the selected model", or reports an API error.** The gateway refused the request; the playbook's [Troubleshooting](lemonade-on-kubernetes.md#troubleshooting) table says why for each code. A 403 usually means no engine serves the template's model for the key's tags, and a 401 that the key was closed or expired.
