"""The download Job: Lemonade takes turns with it, reaches nothing itself, stays offline whatever its saved settings say, stays stopped when the Job fails, and doesn't start on a file changed since."""

import copy
import datetime
import json
import pathlib
import socket
import subprocess
import time

import pytest
from conftest import kubectl

CHART = pathlib.Path(__file__).parents[2] / "deploy/chart/lemonetes"
LEMONADE = "app.kubernetes.io/component=lemonade"
# Flips the lowest bit of a file's last byte, so a second run restores it.
FLIP = "open my $f, '+<', $ARGV[0] or die $!; seek $f, -1, 2; read $f, my $b, 1; seek $f, -1, 2; print $f chr(ord($b) ^ 1)"
# Saves offline as true or false in Lemonade's config.json, as a setting changed through Lemonade is.
SAVE_OFFLINE = (
    'my $p = "$ENV{HOME}/.config/lemonade/config.json"; my $c = {};'
    ' if (open my $f, "<", $p) { local $/; $c = decode_json(<$f>) }'
    ' $c->{offline} = $ARGV[0] eq "true" ? JSON::PP::true : JSON::PP::false;'
    ' open my $f, ">", $p or die $!; print $f encode_json($c)'
)


@pytest.fixture(scope="module", autouse=True)
def upgrades(pytestconfig: pytest.Config) -> None:
    if not pytestconfig.getoption("--upgrades"):
        pytest.skip("run with --upgrades, which upgrades the install and rolls it back")


def helm(*args: str) -> subprocess.CompletedProcess:
    """Runs helm on the install's release.

    Args:
        args: The command's arguments, after the namespace.

    Returns:
        The finished command, which may have failed.
    """
    return subprocess.run(
        ["helm", "-n", "lemonade", *args], check=False, capture_output=True, text=True
    )


def upgrade_models(
    tmp_path: pathlib.Path, models: list[dict]
) -> subprocess.CompletedProcess:
    """Upgrades the install with these models, keeping its other values.

    Args:
        tmp_path: A directory for the values file.
        models: The models to declare.

    Returns:
        The finished upgrade, which may have failed.
    """
    values = tmp_path / "models.json"
    values.write_text(json.dumps({"models": models}))
    return helm(
        "upgrade",
        "lemonade",
        str(CHART),
        "--reset-then-reuse-values",
        "--timeout=10m",
        "-f",
        str(values),
    )


def roll_back() -> None:
    """Rolls the install back to its previous revision and waits for Lemonade."""
    rolled = helm("rollback", "lemonade", "--timeout=10m")
    assert rolled.returncode == 0, rolled.stderr
    kubectl("rollout", "status", "deploy/lemonade", "--timeout=15m")


def started_after_download() -> None:
    """Checks that Lemonade's pod came after the latest download, and waited for it."""
    job = json.loads(kubectl("get", "job", "lemonade-download", "-o", "json"))
    assert job["status"].get("succeeded") == 1, job["status"]
    (pod,) = json.loads(kubectl("get", "pods", "-l", LEMONADE, "-o", "json"))["items"]
    created = datetime.datetime.fromisoformat(pod["metadata"]["creationTimestamp"])
    done = datetime.datetime.fromisoformat(job["status"]["completionTime"])
    assert created >= done, (created, done)
    waited = kubectl("logs", pod["metadata"]["name"], "-c", "download")
    assert "lemon3s: waiting for revision" in waited, waited


@pytest.fixture
def declared() -> list[dict]:
    values = helm("get", "values", "lemonade", "-o", "json")
    return json.loads(values.stdout)["models"]


def test_lemonade_started_after_the_download_job():
    kubectl("rollout", "status", "deploy/lemonade", "--timeout=5m")
    started_after_download()


def test_lemonade_reaches_nothing_outside_the_cluster():
    address = socket.gethostbyname("huggingface.co")
    for target in [
        ["https://huggingface.co"],
        ["--resolve", f"huggingface.co:443:{address}", "https://huggingface.co"],
    ]:
        reached = subprocess.run(
            ["kubectl", "-n", "lemonade", "exec", "deploy/lemonade", "-c", "lemonade"]
            + ["--", "curl", "-sS", "-m", "10", "-o", "/dev/null", *target],
            check=False,
            capture_output=True,
            text=True,
        )
        # curl's codes for a name it couldn't resolve, a refused connection, and a timeout.
        assert reached.returncode in (6, 7, 28), (target, reached)


def test_a_wrong_pin_fails_the_upgrade_and_lemonade_stays_stopped(tmp_path, declared):
    pinned = declared[0]["checkpoints"]["main"]["files"]
    wrong = copy.deepcopy(declared)
    wrong[0]["checkpoints"]["main"]["files"] = {path: "0" * 64 for path in pinned}
    upgraded = upgrade_models(tmp_path, wrong)
    try:
        assert upgraded.returncode != 0, upgraded.stdout
        assert "pre-upgrade hooks failed" in upgraded.stderr, upgraded.stderr
        failed = kubectl(
            "get",
            "job",
            "lemonade-download",
            "-o",
            'jsonpath={.status.conditions[?(@.type=="Failed")].reason}',
        )
        assert failed == "PodFailurePolicy", failed
        log = kubectl("logs", "job/lemonade-download")
        assert f"{next(iter(pinned))}: FAILED" in log, log
        assert f"lemon3s: user.{declared[0]['name']} differs from its pins" in log, log
        replicas = kubectl("get", "deploy/lemonade", "-o", "jsonpath={.spec.replicas}")
        assert replicas == "0", replicas
        assert kubectl("get", "pods", "-l", LEMONADE, "-o", "name") == ""
    finally:
        roll_back()
    started_after_download()


def test_a_file_changed_after_the_download_keeps_lemonade_from_starting(declared):
    name = declared[0]["name"]
    pinned = next(iter(declared[0]["checkpoints"]["main"]["files"]))
    listed = kubectl(
        "exec",
        "deploy/lemonade",
        "-c",
        "lemonade",
        "--",
        "sh",
        "-c",
        'curl -sf -H "Authorization: Bearer $LEMONADE_API_KEY" '
        f'"http://127.0.0.1:13305/v1/models/user.{name}/files?include_paths=true"',
    )
    (path,) = [
        file["path"]
        for file in json.loads(listed)["files"]
        if file["path"].endswith(f"/{pinned}")
    ]
    # Lemonade's own container can write the volume, as an engine it runs could.
    kubectl("exec", "deploy/lemonade", "-c", "lemonade", "--", "perl", "-e", FLIP, path)
    try:
        kubectl("delete", "pods", "-l", LEMONADE)
        kubectl(
            "wait",
            "pods",
            "-l",
            LEMONADE,
            "--for=jsonpath={.status.initContainerStatuses[0].lastState.terminated.exitCode}=2",
            "--timeout=3m",
        )
        (pod,) = json.loads(kubectl("get", "pods", "-l", LEMONADE, "-o", "json"))[
            "items"
        ]
        assert "running" not in pod["status"]["containerStatuses"][0]["state"], pod
        # The init container keeps retrying, and its log is the latest run's, so read one that has ended.
        differs = f"lemon3s: user.{name} differs from its pins"
        deadline = time.monotonic() + 120
        while True:
            log = subprocess.run(
                ["kubectl", "-n", "lemonade", "logs", pod["metadata"]["name"]]
                + ["-c", "download"],
                check=False,
                capture_output=True,
                text=True,
            ).stdout
            if differs in log or time.monotonic() > deadline:
                break
            time.sleep(1)
        assert f"{pinned}: FAILED" in log, log
        assert differs in log, log
    finally:
        image = kubectl(
            "get",
            "deploy/lemonade",
            "-o",
            "jsonpath={.spec.template.spec.containers[0].image}",
        )
        restore = {
            "apiVersion": "v1",
            "kind": "Pod",
            "metadata": {"name": "lemonade-restore"},
            "spec": {
                "restartPolicy": "Never",
                "securityContext": {
                    "runAsNonRoot": True,
                    "runAsUser": 10001,
                    "seccompProfile": {"type": "RuntimeDefault"},
                },
                "containers": [
                    {
                        "name": "restore",
                        "image": image,
                        "command": ["perl", "-e", FLIP, path],
                        "securityContext": {
                            "allowPrivilegeEscalation": False,
                            "capabilities": {"drop": ["ALL"]},
                        },
                        "volumeMounts": [
                            {"name": "data", "mountPath": "/var/lib/lemonade"}
                        ],
                    }
                ],
                "volumes": [
                    {
                        "name": "data",
                        "persistentVolumeClaim": {"claimName": "lemonade-models"},
                    }
                ],
            },
        }
        subprocess.run(
            ["kubectl", "-n", "lemonade", "create", "-f", "-"],
            input=json.dumps(restore),
            check=True,
            capture_output=True,
            text=True,
        )
        kubectl(
            "wait",
            "pod/lemonade-restore",
            "--for=jsonpath={.status.phase}=Succeeded",
            "--timeout=3m",
        )
        kubectl("delete", "pod/lemonade-restore")
        kubectl("delete", "pods", "-l", LEMONADE)
        kubectl("rollout", "status", "deploy/lemonade", "--timeout=5m")
    started_after_download()


def test_adding_a_model_downloads_it_before_lemonade_serves_it(tmp_path, declared):
    again = {**declared[0], "name": f"{declared[0]['name']}-Again"}
    upgraded = upgrade_models(tmp_path, [*declared, again])
    try:
        assert upgraded.returncode == 0, upgraded.stderr
        kubectl("rollout", "status", "deploy/lemonade", "--timeout=15m")
        started_after_download()
        listed = kubectl(
            "exec",
            "deploy/lemonade",
            "-c",
            "lemonade",
            "--",
            "lemonade",
            "list",
            "--downloaded",
        )
        assert again["name"] in listed.split(), listed
    finally:
        roll_back()


def test_an_offline_saved_in_lemonades_settings_changes_neither_lemonade_nor_the_download(
    tmp_path, declared
):
    name = declared[0]["name"]
    save = ["exec", "deploy/lemonade", "-c", "lemonade", "--", "perl", "-MJSON::PP"]
    kubectl(*save, "-e", SAVE_OFFLINE, "false")
    kubectl("delete", "pods", "-l", LEMONADE)
    kubectl("rollout", "status", "deploy/lemonade", "--timeout=5m")
    pulled = subprocess.run(
        ["kubectl", "-n", "lemonade", "exec", "deploy/lemonade", "-c", "lemonade"]
        + ["--", "lemonade", "pull", f"user.{name}"],
        check=False,
        capture_output=True,
        text=True,
    )
    assert pulled.returncode != 0, pulled
    assert "Lemond is in offline mode" in pulled.stdout + pulled.stderr, pulled
    kubectl(*save, "-e", SAVE_OFFLINE, "true")
    saved = {**declared[0], "name": f"{name}-Saved"}
    upgraded = upgrade_models(tmp_path, [*declared, saved])
    try:
        assert upgraded.returncode == 0, upgraded.stderr
        kubectl("rollout", "status", "deploy/lemonade", "--timeout=15m")
        listed = kubectl(
            "exec",
            "deploy/lemonade",
            "-c",
            "lemonade",
            "--",
            "lemonade",
            "list",
            "--downloaded",
        )
        assert saved["name"] in listed.split(), listed
    finally:
        roll_back()
