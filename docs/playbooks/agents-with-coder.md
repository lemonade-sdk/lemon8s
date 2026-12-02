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

## Run the demo

The demo takes a host with one of the Kubernetes distributions the README lists, or Windows with Rancher Desktop, to Claude Code answering through the gateway in a Coder workspace. [demo.sh](../../deploy/coder/demo.sh) runs every step, and CI runs the same script on every distribution and on Windows, with a small workspace of its own in place of Claude Code's.

You need `kubectl`, [Helm](https://helm.sh/docs/intro/install/), [jq](https://jqlang.org/download/), `curl`, and `openssl`, and to build the images, Docker on Linux, or Rancher Desktop's `nerdctl` on Windows, where you run the script in Git Bash. On kind and minikube, their own CLI loads the images; on K3s, RKE2, kubeadm, and k0s, `sudo` does.

```bash
git clone https://github.com/lemonade-sdk/lemonetes && cd lemonetes
deploy/coder/demo.sh --distribution k3s
```

Give `--distribution` your distribution: `k3s`, `rke2`, `kubeadm`, `k0s`, `kind`, `minikube`, or `rancher-desktop`. The script keeps its files in `.demo`, the CLIs, the Coder password, and an operator's kubeconfig included, so only you should read them. It can run again after a failure, and continues from what's there. It:

1. Builds the gateway's image, the `lemon8s` CLI, and the workspace's image, and loads the images into the cluster, since no one publishes them yet. Claude Code's license doesn't allow others to redistribute it, so lemon8s never publishes an image with it: the [Dockerfile](../../deploy/coder/claude-code/Dockerfile) downloads Claude Code from npm and checks its SHA-256 when you build.
2. Installs lemon8s with its gateway, or adds the gateway to the README's install, with the model and engine in [demo.yaml](../../deploy/coder/demo.yaml): Qwen3-0.6B, small enough for any host's CPU, and an engine for keys with no tags. Without an install, it installs lemon8s on the CPU; for a GPU, install lemon8s as the README does first. It replaces the install's models and engines with the demo's, so run it on a test cluster, or before you declare your own.
3. Installs PostgreSQL, the `agents` namespace with its NetworkPolicy, and Coder 2.40.0 from its own chart, checked by its SHA-256. [postgres.yaml](../../deploy/coder/postgres.yaml) is one PostgreSQL pod with a 1 GiB volume, for trying it out; for a team, use a managed database or one run by an operator such as [CloudNativePG](https://cloudnative-pg.io), with backups, and put its address in the `coder-db` Secret's `url`.
4. Copies the gateway's certificate into the `agents` namespace, for workspaces to trust, gives ana a lemon8s User, and issues ana's key straight into the Secret ana's workspaces read, `lemon8s-key-ana`.
5. Forwards Coder to <http://localhost:8080>, checks that this cluster's Coder answers there, downloads Coder's CLI from Coder through the Kubernetes API, makes ana Coder's first user, who administers it, and pushes the [template](../../deploy/coder/template/main.tf) with the engine's model and its context, `ctxSize`. Claude Code doesn't know a local model's context: without the template's `context_tokens`, it assumes 1,000,000 tokens.
6. Creates ana's workspace, `demo`, asks Claude Code to reply "pong", and checks that the workspace reaches the gateway, but not the internet or Lemonade's pod.

Then sign in to Coder's dashboard at <http://localhost:8080> as `ana@example.com`, with the password in `.demo/coder-password`, and open Claude Code in the `demo` workspace. The port-forward runs in the background until the host restarts or you end it; the script starts it again. To reach the dashboard from another computer, forward the port over SSH, as the playbook's [Reach it from another computer](lemonade-on-kubernetes.md#reach-it-from-another-computer) does. To serve it to a team, give Coder an HTTPS address of its own, as Coder's [Kubernetes guide](https://coder.com/docs/install/kubernetes) shows.

Qwen3-0.6B answers, but it's too small for real work. For a model that calls tools well, on a GPU, change the model in `demo.yaml`, with its pins, as [Declare models](lemonade-on-kubernetes.md#declare-models) says, and its engine's `ctxSize`, then run the script again. Claude Code's first request holds about 9,500 tokens of its own instructions and tools, so give the engine a `ctxSize` of 32,768 or more. A later turn reuses the engine's prompt cache for the conversation so far, while the conversation holds one of the engine's `engineParallel` slots: on a Strix Halo's CPU, with the demo's engine, Claude Code's first request through the gateway processed 9,459 tokens in 14.8 seconds, and the same request again processed 1. With more people taking turns than the engine has slots, a turn processes its whole conversation again. People with the same tags share the cache, with what that lets them infer, as the [gateway's playbook](lemonade-on-kubernetes.md#give-each-person-a-key-through-the-gateway) says.

## Give a person an agent

These steps use the CLIs and the operator's kubeconfig the demo left in `.demo`, from the repository's root:

```bash
export CODER_CONFIG_DIR=$PWD/.demo/coder-config CODER_USE_KEYRING=false PATH=$PWD/.demo/bin:$PATH
```

1. Add them to Coder, in the dashboard's **Admin settings**, **Users**, or with `coder users create --username lee --email lee@example.com`, which prints their password.
2. Give them a lemon8s User, with the tags they're cleared for, as the playbook's [gateway steps](lemonade-on-kubernetes.md#give-each-person-a-key-through-the-gateway) do, then issue their key straight into the Secret their workspaces read, named for their Coder username in lowercase, since Kubernetes names can't hold capitals, so `Lee`'s is `lemon8s-key-lee`:

   ```bash
   kubectl -n agents create secret generic lemon8s-key-lee --from-literal=key="$(KUBECONFIG=.demo/operator.json lemon8s -n lemonade session create --user lee --expires 30d)"
   ```

   Add `--label` with tags to give the key tags, as long as an engine serves the template's model for exactly those tags.
3. They create a workspace from the `claude-code` template, in the dashboard or with `coder create --template claude-code <name>`.

A key lasts at most `sessions.maxLifetimeDays`, 30 days by default. To give them a new one, delete their Secret, issue a key into it again, and restart their workspaces. To take an agent's access away, close its key, then delete the Secret:

```bash
kubectl -n agents get secret lemon8s-key-lee -o jsonpath='{.data.key}' | base64 -d | KUBECONFIG=.demo/operator.json lemon8s -n lemonade session close
kubectl -n agents delete secret lemon8s-key-lee
```

When the gateway's certificate changes, as the playbook's gateway step 3 says, copy it into the `lemon8s-ca` ConfigMap again, as `demo.sh` does, and restart the workspaces.

## Open Claude Code

- **In the browser:** the workspace's **Claude Code** button opens it in a terminal in the browser, and **Terminal** opens a shell.
- **From a terminal:** `coder ssh -t demo -- claude`, or `coder ssh demo` and then `claude`. A question for one answer: `coder ssh demo -- 'claude -p "<question>"'`.
- **The first time,** Claude Code asks for a text style, shows its security notes, and asks whether you trust the folder. In the home folder, the answer lasts only that session; in a project's folder, Claude Code keeps it.
- **Code in and out:** workspaces can't reach the internet, so they can't clone from GitHub. Copy a folder in with `tar -c -C <folder> . | coder ssh demo -- 'mkdir -p project && tar -x -C project'`, and back out with `coder ssh demo -- 'tar -c -C project .' | tar -x -C <folder>`. To let workspaces reach a Git server of your own, add its address to the egress of the NetworkPolicy in [agents.yaml](../../deploy/coder/agents.yaml).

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
- **Claude Code's token counts read 0:** Lemonade's Messages API reports no usage, so the counts Claude Code shows are 0. It estimates its context itself, though: with `CLAUDE_CODE_MAX_CONTEXT_TOKENS` set to the engine's context, it refused an over-long prompt and started compacting on its own. The 0.6B test model returned an empty summary when it compacted; whether a model large enough for real work writes a usable one is untested.
- **A closed key's current answer finishes:** closing a key refuses its new requests at once, but an answer already streaming runs to its end, as the playbook's gateway section says.
- **The home folder's size isn't enforced** on K3s's default storage, as for Lemonade's models, so an agent can fill the host's disk.

## Uninstall

`helm -n coder uninstall coder`, then `kubectl delete namespace coder agents`, removes Coder, its database, and every workspace, with their volumes, keys, and CA. The keys still work at the gateway until you close them, or delete their Users. End the port-forward to Coder, then remove `.demo`. The playbook's [Uninstall](lemonade-on-kubernetes.md#uninstall) removes lemon8s.

## Troubleshooting

**A workspace never connects.** `kubectl -n agents describe pod` shows why. `CreateContainerConfigError`, with `secret "lemon8s-key-<name>" not found` among its events, means the person has no key yet: issue one, as in [Give a person an agent](#give-a-person-an-agent). `ErrImagePull` or `ImagePullBackOff` means the image isn't on the node: run the demo's script again with your distribution. `FailedScheduling`, with `Insufficient cpu` or `Insufficient memory`, means the node has no room left for it: `kubectl describe node` shows what its pods request. `demo.sh` waits 5 minutes for the agent, then shows the pod.

**`demo.sh` stops.** The lines before it say which step failed: fix that, and run the script again, which continues from what's there. `Coder didn't answer at http://127.0.0.1:8080`, or `Another Coder answers at http://127.0.0.1:8080`, means another program holds port 8080.

**Claude Code says "SSL certificate verification failed".** The `lemon8s-ca` ConfigMap is missing or holds an old certificate. Copy the certificate into it again, as `demo.sh` does, and restart the workspace.

**Claude Code says "Not logged in · Please run /login".** The gateway refused the key, with a 401: it was closed or expired, or its User was deleted. Claude Code retries for about three minutes before it says so. Issue a new key into the person's Secret, as in [Give a person an agent](#give-a-person-an-agent), and restart their workspace.

**Claude Code says "Failed to authenticate. API Error: 403 no_deployment_for_label: this key may not use that model".** No engine serves the template's model for exactly the key's tags: add one, or issue a key with an engine's tags.

**Claude Code reports another API error.** The gateway refused the request, and the error's code says why, as the playbook's [Troubleshooting](lemonade-on-kubernetes.md#troubleshooting) table explains.
