"""Check both a pre-voice export and an already customized Quicker action."""

from copy import deepcopy
from pathlib import Path
import runpy
import unittest


BUILDER = runpy.run_path(str(Path(__file__).resolve().parents[2] / "quicker/build-update-action.py"))


def launcher_export():
    step, branch = BUILDER["step"], BUILDER["branch"]
    download = step("download", "", {"url": "old"})
    install = step("subprogram", "", {"var:operation": "install"})
    welcome = branch("首次使用", "string.IsNullOrEmpty({programPath})", [
        step("comment", "", {"note": ""}), step("MsgBox", "", {}),
        branch("下载", '{choice} == "download"', [download, install]),
    ])
    ready = branch("打开词库", "!string.IsNullOrEmpty({programPath})",
                   [step("run", "打开词库", {"args": "--page dict"})])
    return {
        "SharedActionInfo": {"SharedActionId": BUILDER["SHARED_ID"], "SharedActionRevision": 15},
        "Presentation": {"Title": "困困输入法", "Description": "作者的短描述", "Icon": "existing"},
        "Options": {"MinQuickerVersion": "2.3.19"},
        "OperationPayload": {
            "Steps": [step("comment", "", {}), step("subprogram", "", {}), welcome, ready],
            "Variables": [],
            "SubPrograms": [{"Name": BUILDER["SUBPROGRAM"], "Variables": [],
                             "Steps": [step("csscript", "", {"script": "old launcher"})]}],
        },
    }


class QuickerVoiceActionTests(unittest.TestCase):
    def test_release_adds_voice_before_install_and_keeps_the_dictionary_launch(self):
        action = launcher_export()
        before = deepcopy(action)
        BUILDER["build"](action)
        voice, *ordinary = action["OperationPayload"]["Steps"]
        self.assertEqual(action["Presentation"], before["Presentation"])
        self.assertEqual(action["SharedActionInfo"], before["SharedActionInfo"])
        self.assertEqual(ordinary[-1]["IfSteps"][-1], before["OperationPayload"]["Steps"][-1]["IfSteps"][-1])
        self.assertEqual(ordinary[-1]["IfSteps"][0]["InputParams"]["var:operation"]["Value"], "check")
        self.assertEqual(action["Options"]["MinQuickerVersion"], "2.3.51")
        self.assertEqual(voice["InputParams"]["condition"]["Value"], '$={quicker_in_param} == "voice"')
        record, stop = voice["IfSteps"]
        self.assertEqual(record["StepRunnerKey"], "sys:recordSound")
        self.assertEqual(record["InputParams"]["operation"]["Value"], "asr_auto")
        self.assertEqual(record["InputParams"]["asrSilenceSeconds"]["Value"], "1.5")
        self.assertEqual(record["InputParams"]["stopIfFail"]["Value"], "0")
        self.assertEqual(record["OutputParams"], {"speechContent": "voiceText"})
        self.assertEqual(stop["StepRunnerKey"], "sys:stop")
        self.assertEqual(stop["InputParams"]["return"]["Value"], '$="KKVOICE/1\\n" + {voiceText}')

    def test_rebuilding_preserves_a_customized_voice_branch_and_higher_host_version(self):
        action = BUILDER["build"](launcher_export())
        action["OperationPayload"]["Steps"][0]["IfSteps"][0]["InputParams"]["asrSilenceSeconds"]["Value"] = "2.0"
        action["Options"]["MinQuickerVersion"] = "2.4.0"
        self.assertEqual(BUILDER["build"](deepcopy(action)), action)

    def test_migrate_voice_paste_and_keep_existing_recognition_options(self):
        action = BUILDER["build"](launcher_export())
        payload = action["OperationPayload"]
        voice = payload["Steps"][0]
        record = voice["IfSteps"][0]
        record["InputParams"]["asrSilenceSeconds"]["Value"] = "2.0"
        step = BUILDER["step"]
        voice["IfSteps"] = [
            step("getWindowTitle", "", {}, {"handle": "voiceStartWindow"}), record,
            step("simpleIf", "有识别文字时再填入", {}), step("stop", "", {"method": "default"})]
        payload["Variables"] += [dict(BUILDER["variable"](key), Type=1)
                                 for key in ["voiceStartWindow", "voiceEndWindow"]]
        original_launcher = deepcopy(payload["Steps"][1:])
        BUILDER["ensure_voice_input"](action)
        self.assertEqual([s["StepRunnerKey"] for s in voice["IfSteps"]], ["sys:recordSound", "sys:stop"])
        self.assertEqual(voice["IfSteps"][0]["InputParams"]["asrSilenceSeconds"]["Value"], "2.0")
        self.assertEqual(payload["Steps"][1:], original_launcher)
        self.assertFalse(any(v["Key"] in ("voiceStartWindow", "voiceEndWindow") for v in payload["Variables"]))


if __name__ == "__main__":
    unittest.main()
