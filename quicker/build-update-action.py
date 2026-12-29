"""Build the Windows launcher and voice entry in an exported KunKunIME Quicker action."""

import argparse
import json
from pathlib import Path


DIRECTORY = Path(__file__).resolve().parent
SHARED_ID = "97a34a52-d2fd-4505-ab9b-0961e7718c53"
SUBPROGRAM = "定位或准备困困输入法"
CHECK_NOTE = "检查 Windows 正式版"
VOICE_CONDITION = '{quicker_in_param} == "voice"'
# QuickerStarter may encode stdout using the Windows console code page.
# ASCII framing keeps every UTF-8 byte intact even there, including on cancel.
OLD_VOICE_RETURN = '$="KKVOICE/1\\n" + {voiceText}'
VOICE_RETURN = '$="KKVOICE/2:" + {voiceText}'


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


def ensure_voice_input(action):
    payload = action["OperationPayload"]
    steps = payload["Steps"]
    voice_entries = [i for i, item in enumerate(steps)
                     if item.get("InputParams", {}).get("condition", {}).get("Value") == "$=" + VOICE_CONDITION]
    if voice_entries and voice_entries != [0]:
        raise ValueError("The voice branch must occur once, before checking for an installation.")
    encode = step("stringProcess", "将识别原文编码为 UTF-8 Base64", {
        "data": '$={voiceText} ?? ""', "method": "base64Encode", "srcEncoding": "utf-8",
        "stopIfFail": "1"}, {"output": "voiceText"})
    return_text = step("stop", "返回识别文本给困困", {"method": "default", "return": VOICE_RETURN})
    if not voice_entries:
        if any(v["Key"] == "voiceText" for v in payload["Variables"]):
            raise ValueError("The existing variable voiceText is not part of the voice branch.")
        payload["Variables"].append(dict(variable("voiceText"), Desc="识别原文"))
        record = step("recordSound", "说完停顿 1.5 秒后识别", {
            "operation": "asr_auto", "asrSilenceSeconds": "1.5", "stopIfFail": "0"}, {"speechContent": "voiceText"})
        voice = branch("语音输入", VOICE_CONDITION, [record, encode, return_text])
        voice["ElseSteps"] = []
        steps.insert(0, voice)
    else:
        voice = steps[0]["IfSteps"]
        shape = [s["StepRunnerKey"] for s in voice]
        if shape == ["sys:getWindowTitle", "sys:recordSound", "sys:simpleIf", "sys:stop"]:
            # Previous releases pasted their own result. The IME now owns focus
            # checks, correction and commit. Keep the user's recognition settings.
            if (voice[0]["OutputParams"].get("handle") != "voiceStartWindow"
                    or voice[1]["OutputParams"].get("speechContent") != "voiceText"
                    or voice[2].get("Note") != "有识别文字时再填入"):
                raise ValueError("Unexpected customized voice steps.")
            voice[1]["InputParams"]["stopIfFail"] = {"Value": "0"}
            steps[0]["IfSteps"] = [voice[1], encode, return_text]
            other_steps = json.dumps(steps + payload["SubPrograms"], ensure_ascii=False)
            payload["Variables"] = [v for v in payload["Variables"]
                                    if v["Key"] not in {"voiceStartWindow", "voiceEndWindow"}
                                    or v["Key"] in other_steps]
        elif (shape == ["sys:recordSound", "sys:stop"]
              and voice[0]["OutputParams"].get("speechContent") == "voiceText"
              and voice[-1]["InputParams"].get("return", {}).get("Value") == OLD_VOICE_RETURN):
            steps[0]["IfSteps"] = [voice[0], encode, return_text]
        elif (shape != ["sys:recordSound", "sys:stringProcess", "sys:stop"]
              or voice[0]["OutputParams"].get("speechContent") != "voiceText"
              or voice[1]["InputParams"].get("method", {}).get("Value") != "base64Encode"
              or voice[1]["InputParams"].get("srcEncoding", {}).get("Value") != "utf-8"
              or voice[1]["InputParams"].get("data", {}).get("Value") != '$={voiceText} ?? ""'
              or voice[1]["OutputParams"].get("output") != "voiceText"
              or voice[-1]["InputParams"].get("return", {}).get("Value") != VOICE_RETURN):
            raise ValueError("Cannot identify the existing voice return branch.")

    options = action["Options"]
    current = tuple(map(int, (options.get("MinQuickerVersion") or "0").split(".")))
    if current < (2, 3, 51):
        options["MinQuickerVersion"] = "2.3.51"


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
    embedded = runner["InputParams"].setdefault("script", {})
    launcher = source()
    if (embedded.get("Value") or "").replace("\r\n", "\n") != launcher:
        embedded["Value"] = launcher
    for name in ("currentVersion", "newVersion", "updateUrl", "updateSha", "updateSize", "upgradeError", "upgradeNotice", "componentMessage"):
        if not any(v["Key"] == name for v in payload["Variables"]):
            payload["Variables"].append(variable(name))
    for name in ("currentVersion", "newVersion", "updateUrl", "updateSha", "updateSize", "upgradeNotice"):
        if not any(v["Key"] == name for v in sub["Variables"]):
            sub["Variables"].append(variable(name, is_input=name in ("newVersion", "updateSha", "updateSize"),
                                             is_output=name != "newVersion"))

    welcome_gate, = (s for s in payload["Steps"] if s["StepRunnerKey"] == "sys:simpleIf"
                     and s["InputParams"].get("condition", {}).get("Value") == "$=string.IsNullOrEmpty({programPath})")
    welcome = welcome_gate["IfSteps"]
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
                 {"result": "upgradeError", "upgradeNotice": "upgradeNotice"})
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
        branch("说明升级时保留的自定义内容", "!string.IsNullOrEmpty({upgradeNotice})", [
            step("MsgBox", "列出未覆盖的文件", {"operation": "default",
                 "title": "困困输入法 · 已保留本地修改", "message": ref("upgradeNotice"),
                 "icon": "Information", "buttons": "OK"})]),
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
    ensure_voice_input(action)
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
