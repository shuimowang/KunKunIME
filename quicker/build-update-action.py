"""Embed the Windows update code into an exported KunKunIME Quicker action."""

import argparse
import json
from pathlib import Path


DIRECTORY = Path(__file__).resolve().parent
SHARED_ID = "97a34a52-d2fd-4505-ab9b-0961e7718c53"
SUBPROGRAM = "定位或准备困困输入法"
CHECK_NOTE = "检查 Windows 正式版"


def variable(key, *, is_input=False, is_output=False):
    return {"Key": key, "Type": 0, "Desc": "", "IsLocked": False,
            "SaveState": False, "IsInput": is_input, "IsOutput": is_output,
            "DefaultValue": "", "ParamName": "", "Group": ""}


def ref(key):
    return {"VarKey": key}


def step(module, note, inputs, outputs=None):
    return {"StepRunnerKey": "sys:" + module, "Note": note, "Disabled": False,
            "Collapsed": False, "DelayMs": 0,
            "InputParams": {k: v if isinstance(v, dict) else {"Value": v} for k, v in inputs.items()},
            "OutputParams": outputs or {}}


def branch(note, expression, steps):
    node = step("simpleIf", note, {"condition": "$=" + expression})
    node["IfSteps"] = steps
    return node


def call(note, operation, inputs, outputs):
    return step("subprogram", note,
                {"subProgram": SUBPROGRAM, "var:operation": operation,
                 **{"var:" + k: ref(v) for k, v in inputs.items()}},
                {"var:" + k: v for k, v in outputs.items()})


def source():
    imports = []
    bodies = []
    for filename in ["Launcher.cs", "KunkunReleaseCheck.cs", "KunkunPackageUpgrade.cs", "KunkunTsfStatus.cs"]:
        lines = (DIRECTORY / filename).read_text(encoding="utf-8-sig").splitlines()
        while lines and (lines[0].startswith("using ") or not lines[0].strip()):
            directive = lines.pop(0)
            if directive and directive not in imports:
                imports.append(directive)
        bodies.append("\n".join(lines))
    return "\n".join(imports) + "\n\n" + "\n\n".join(bodies) + "\n"


def build(action):
    if action["SharedActionInfo"]["SharedActionId"].lower() != SHARED_ID:
        raise ValueError("The input must be an export of the shared KunKunIME action.")
    payload = action["OperationPayload"]
    sub, = (s for s in payload["SubPrograms"] if s["Name"] == SUBPROGRAM)
    runner, = sub["Steps"]
    if runner["StepRunnerKey"] != "sys:csscript":
        raise ValueError("Unexpected launcher implementation")
    runner["InputParams"]["script"] = {"Value": source()}
    for name in ("currentVersion", "newVersion", "updateUrl", "updateSha", "updateSize", "upgradeError", "componentMessage"):
        if not any(v["Key"] == name for v in payload["Variables"]):
            payload["Variables"].append(variable(name))
    for name in ("currentVersion", "newVersion", "updateUrl", "updateSha", "updateSize"):
        if not any(v["Key"] == name for v in sub["Variables"]):
            sub["Variables"].append(variable(name, is_input=name in ("newVersion", "updateSha", "updateSize"),
                                             is_output=name != "newVersion"))

    welcome = payload["Steps"][2]["IfSteps"]
    welcome[0]["InputParams"]["note"] = {"Value": "未找到可用的困困输入法。可下载 Windows x64 正式版，也可选择已经解压的 KunKunIME.exe。"}
    first_install = welcome[2]["IfSteps"]
    fetch = next(s for s in first_install if s["StepRunnerKey"] == "sys:download")
    install = next(s for s in first_install if s["InputParams"].get("var:operation", {}).get("Value") == "install")
    first_label = "查询可安装的 Windows 正式版"
    if first_install[0].get("Note") != first_label:
        first_install.insert(0, call(first_label, "checkInstall", {}, {
            "result": "newVersion", "updateUrl": "updateUrl", "updateSha": "updateSha", "updateSize": "updateSize",
        }))
    fetch["InputParams"]["url"] = ref("updateUrl")
    fetch["Note"] = "下载所选 Windows 正式包"
    for name in ("newVersion", "updateSha", "updateSize"):
        install["InputParams"]["var:" + name] = ref(name)

    ready = payload["Steps"][-1]
    launch = ready["IfSteps"][-1]
    if ready["StepRunnerKey"] != "sys:simpleIf" or launch["StepRunnerKey"] != "sys:run":
        raise ValueError("Cannot identify the normal dictionary launch")
    if len(ready["IfSteps"]) != 1 and ready["IfSteps"][0].get("Note") != CHECK_NOTE:
        raise ValueError("The existing launch sequence has changed; inspect the export first")

    check = call(CHECK_NOTE, "check", {"selectedFile": "programPath"},
                 {"result": "newVersion", **{k: k for k in ("currentVersion", "updateUrl", "updateSha", "updateSize")}})
    prompt = step("MsgBox", "选择现在升级或直接打开词库", {
        "operation": "custom", "title": "困困输入法有新版本",
        "message": "$$本机版本　v{currentVersion}\n可升级版本　v{newVersion}\n\n升级会短暂停用输入法，保留个人设置和词库，完成后打开拼音主词库。",
        "icon": "Information", "customButtons": "一键升级|upgrade\n稍后打开词库|later",
        "defaultButton": "later"}, {"result": "choice"})
    download = step("download", "下载并显示进度", {
        "url": ref("updateUrl"), "savePath": ref("stageDir"), "saveName": "package.zip",
        "showProgress": "true", "autoRename": "false", "stopIfFail": "false", "expireSeconds": "600"},
        {"isSuccess": "downloaded"})
    apply = call("校验并升级本机程序", "upgrade",
                 {"selectedFile": "programPath", **{k: k for k in ("stageDir", "downloaded", "newVersion", "updateSha", "updateSize")}},
                 {"result": "upgradeError"})
    refresh = branch("按需更新已注册的 Windows 组件", "!string.IsNullOrEmpty({componentMessage})", [
        step("MsgBox", "选择是否刷新系统输入法组件", {
            "operation": "custom", "title": "已升级困困输入法主程序", "message": ref("componentMessage"),
            "icon": "Information", "customButtons": "更新系统组件|refresh\n稍后打开词库|later",
            "defaultButton": "later"}, {"result": "choice"}),
        branch("确认后由 Windows 请求管理员授权", '{choice} == "refresh"', [
            call("刷新已注册的系统组件", "refreshComponents", {"selectedFile": "programPath"}, {"result": "componentMessage"}),
            branch("提示系统组件更新状态", "!string.IsNullOrEmpty({componentMessage})", [
                step("MsgBox", "显示组件提示", {"operation": "default", "title": "困困输入法系统组件",
                     "message": ref("componentMessage"), "buttons": "OK"})])])])
    outcome = branch("报告升级结果", "string.IsNullOrEmpty({upgradeError})", [
        step("notify", "显示完成提示", {"type": "Success", "title": "困困输入法",
             "msg": "$$已升级到 v{newVersion}，个人设置和词库已保留。"}),
        call("检查是否需要更新 Windows 输入法组件", "componentStatus",
             {"selectedFile": "programPath"}, {"result": "componentMessage"}), refresh])
    outcome["StepRunnerKey"] = "sys:if"
    outcome["ElseSteps"] = [step("MsgBox", "显示升级错误", {"operation": "default", "title": "困困输入法升级未完成",
                                                      "message": ref("upgradeError"), "icon": "Warning", "buttons": "OK"})]
    do_upgrade = branch("用户确认后升级", '{choice} == "upgrade"', [
        call("创建本次升级暂存目录", "prepare", {}, {"result": "stageDir"}), download, apply, outcome])
    ready["IfSteps"] = [check, branch("仅在有新版时提示", "!string.IsNullOrEmpty({newVersion})", [prompt, do_upgrade]), launch]
    action["Options"]["LimitSingleInstance"] = True
    payload["LimitSingleInstance"] = True
    action["Presentation"]["Description"] = "打开困困输入法词库，发现新版可一键升级并保留个人设置和词库"
    return action


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    if args.baseline.resolve() == args.output.resolve():
        parser.error("Choose a separate path for the generated action.")
    result = build(json.loads(args.baseline.read_text(encoding="utf-8-sig")))
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
