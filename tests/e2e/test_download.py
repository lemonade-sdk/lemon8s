"""The download Job: Lemonade takes turns with it, reaches nothing itself, and stays stopped when it fails."""

import copy
import datetime
import json
import pathlib
import socket
import subprocess

import pytest
from conftest import kubectl

CHART = pathlib.Path(__file__).parents[2] / "deploy/chart/lemonetes"
LEMONADE = "app.kubernetes.io/component=lemonade"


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
