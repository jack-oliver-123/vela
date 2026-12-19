"""Drive the packaged UI on a disposable Windows Actions runner."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
from http.client import HTTPException
from urllib.request import urlopen

from selenium import webdriver
from selenium.webdriver.common.by import By
from selenium.webdriver.support import expected_conditions as until
from selenium.webdriver.support.ui import WebDriverWait

SERVER = "http://127.0.0.1:4444"


def exercise(driver, home):
    wait = WebDriverWait(driver, 30)

    def click(xpath):
        wait.until(until.element_to_be_clickable((By.XPATH, xpath))).click()

    click("//button[normalize-space(.)='设置' or @title='设置']")
    click("//*[@role='dialog']//*[@role='tab' and normalize-space(.)='关于']")
    panel = (By.CSS_SELECTOR, '[role="dialog"] [role="tabpanel"][data-state="active"]')
    wait.until(until.text_to_be_present_in_element(panel, str(home)))
    click("//*[@role='dialog']//button[normalize-space(.)='运行环境体检']")
    report = json.loads(wait.until(until.visibility_of_element_located(
        (By.CSS_SELECTOR, '[role="dialog"] pre')
    )).text)
    for key in ("acp", "mcp"):
        if report[key]["profiles"] != [] or report[key]["status"] != "unconfigured":
            raise RuntimeError(f"Unexpected {key} configuration in fresh profile")
    click("//*[@role='dialog']//button[normalize-space(.)='关闭']")
    wait.until(until.invisibility_of_element_located((By.CSS_SELECTOR, '[role="dialog"]')))


def main():
    if os.name != "nt" or os.getenv("RUNNER_ENVIRONMENT") != "github-hosted":
        raise SystemExit("Use an isolated GitHub-hosted Windows runner")
    root = Path(os.environ["RUNNER_TEMP"])
    home = Path(tempfile.mkdtemp(prefix="vela-ui-", dir=root))
    app = Path("target/release/vela-desktop.exe").resolve(strict=True)
    edge = Path(os.environ["EDGEWEBDRIVER"]) / "msedgedriver.exe"
    options = webdriver.EdgeOptions()
    options.set_capability("tauri:options", {"application": str(app)})
    server = subprocess.Popen(
        ["tauri-driver", "--native-driver", str(edge)],
        env={**os.environ, "VELA_HOME": str(home)},
    )
    try:
        deadline = time.monotonic() + 45
        last_error = None
        while time.monotonic() < deadline:
            if server.poll() is not None:
                raise RuntimeError("tauri-driver exited before session creation")
            try:
                with urlopen(SERVER + "/status", timeout=5) as response:
                    if json.load(response)["value"]["ready"]:
                        break
            except (OSError, HTTPException) as error:
                # EdgeDriver may still be starting after the proxy accepts connections.
                last_error = error
            time.sleep(0.25)
        else:
            raise TimeoutError("WebDriver did not become ready") from last_error
        with webdriver.Remote(command_executor=SERVER, options=options) as driver:
            try:
                exercise(driver, home)
            except Exception:
                driver.save_screenshot(str(root / "webview-failure.png"))
                raise
    finally:
        if server.poll() is None:
            subprocess.run(["taskkill", "/PID", str(server.pid), "/T", "/F"], check=True)
            server.wait(timeout=10)
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
        print("PASS WebView2 settings, isolated profile and ACP/MCP diagnostics", file=summary)


if __name__ == "__main__":
    main()
