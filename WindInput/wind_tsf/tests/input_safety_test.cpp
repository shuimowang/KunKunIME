// Pure C++ tests. The mock never calls Windows, touches the clipboard or
// injects input. Keep the policy checks active in Release builds as well.
#include "InputSafety.h"
#include "FocusedCaretPolicy.h"
#include "HostClickPolicy.h"
#include <cstdio>
#include <string>

namespace {
int failures = 0;
void Check(bool ok, const char* label)
{
    if (!ok)
    {
        std::fprintf(stderr, "FAIL: %s\n", label);
        ++failures;
    }
}

struct Editor
{
    std::wstring text;
    int writes = 0;
    bool acceptText = true;
    bool closeComposition = true;
    bool Write(const wchar_t* word)
    {
        ++writes;
        if (acceptText) text += word;
        return acceptText;
    }
};

void TestDocumentTarget()
{
    using wind::input::SameTarget;
    Editor a, b;
    auto deliver = [&](Editor* captured, std::uint32_t epoch, Editor* focus,
                       std::uint32_t current, bool foreground) {
        if (SameTarget(epoch, current, captured, focus, foreground))
            focus->Write(L"甲");
    };
    deliver(&a, 1, &b, 2, true);   // old push after switching documents
    deliver(&a, 1, &b, 1, true);   // context changed before OnSetFocus
    deliver(&a, 1, &a, 3, true);   // switched away and back to the same field
    deliver(&a, 1, &a, 1, false);  // desktop lost focus
    deliver(nullptr, 1, &b, 1, true);
    Check(a.text.empty() && b.text.empty() && b.writes == 0,
          "a delayed commit must never write to the second document");
    deliver(&b, 2, &b, 2, true);
    Check(b.text == L"甲" && b.writes == 1, "matching document receives exactly one write");
}

void TestCommitOutcomes()
{
    using namespace wind::input;
    Editor reject, partial;
    reject.acceptText = false;
    partial.closeComposition = false;
    auto commit = [](Editor& editor) {
        const bool wrote = editor.Write(L"丙");
        const auto result = WriteResult(wrote, editor.closeComposition);
        if (ShouldRetry(true, true, result)) editor.Write(L"丙");
        return result;
    };
    Check(commit(reject) == CommitResult::Failed && reject.writes == 1 && reject.text.empty(),
          "rejected SetText is not success");
    Check(commit(partial) == CommitResult::Partial && partial.writes == 1 && partial.text == L"丙",
          "failed EndComposition does not duplicate successfully written text");
    Check(SessionResult(false, CommitResult::Failed, true) == CommitResult::Queued,
          "pending async request stays pending");
    Check(SessionResult(true, CommitResult::Failed, true) == CommitResult::Failed,
          "synchronous rejection cannot masquerade as a queued request");
    Check(SessionResult(true, CommitResult::Complete, false) == CommitResult::Complete,
          "successful write is authoritative");
    Check(!ShouldRetry(false, false, CommitResult::Failed), "no fallback with unknown owner");
    Check(ShouldRetry(true, false, CommitResult::Failed), "same target without composition can fall back");
    Check(!ShouldRetry(true, false, BatchResult(3, 4)), "no whole-string retry after partial send");
    Check(BatchResult(0, 4) == CommitResult::Failed, "zero events fail");
    Check(BatchResult(3, 4) == CommitResult::Partial, "some events report partial");
    Check(BatchResult(4, 4) == CommitResult::Complete, "all events report completion");
}

void TestCaps()
{
    using wind::input::MayCancelCaps;
    Check(!MayCancelCaps(true, false, false, 100, 80, 1, 1), "stale ON mirror cannot turn Caps on");
    Check(!MayCancelCaps(false, true, false, 100, 80, 1, 1), "background target cannot change Caps");
    Check(!MayCancelCaps(true, true, true, 100, 80, 1, 1), "do not race a held key");
    Check(!MayCancelCaps(true, true, false, 800, 80, 1, 1), "discard delayed request");
    Check(!MayCancelCaps(true, true, false, 100, 80, 1, 2), "same thread, different editor");
    Check(!MayCancelCaps(true, true, false, 100, 80, 0, 0), "legacy document cannot be verified");
    Check(!MayCancelCaps(true, true, false, 100, 0, 1, 1), "no request token");
    Check(MayCancelCaps(true, true, false, 100, 80, 1, 1), "fresh ON cancellation allowed");
    Check(MayCancelCaps(true, true, false, 80, 0xfffffff0U, 1, 1), "safe across timer wrap");
}

void TestCaret()
{
    using namespace wind::caret;
    auto visible = [](int x, int y) {
        return (x >= -1920 && x < 0 && y >= -1080 && y < 0) ||
               (x >= 0 && x < 1920 && y >= 0 && y < 1080);
    };
    Check(UsableGuiCaret(true, true, true, 20, visible(-900, -300)), "valid upper-left monitor");
    Check(UsableGuiCaret(true, true, true, 20, visible(0, 0)), "desktop origin");
    Check(!UsableGuiCaret(true, true, true, 20, visible(-900, 300)), "monitor gap");
    Check(!UsableGuiCaret(true, false, true, 20, true), "other control");
    Check(!UsableGuiCaret(false, true, true, 20, true), "other thread");
    Check(!UsableGuiCaret(true, true, false, 20, true), "coordinate conversion failed");
    Check(!UsableGuiCaret(true, true, true, 0, true), "empty caret");
    Check(MayReuse(42, 42, 7, 7, 250, true, true), "short same-editor fallback");
    Check(!MayReuse(42, 43, 7, 7, 1, true, true), "same window, different control");
    Check(!MayReuse(42, 42, 7, 8, 1, true, true), "same control, new session");
    Check(!MayReuse(42, 42, 7, 7, 301, true, true), "expired caret");
    Check(!MayReuse(42, 42, 7, 7, 1, false, true), "moved control");
}
}

int main()
{
    TestDocumentTarget();
    TestCommitOutcomes();
    TestCaps();
    TestCaret();
    Check(!wind::hostclick::SelectsOnRelease(2, 2, 8, 9), "same cell replaced");
    Check(wind::hostclick::SelectsOnRelease(2, 2, 8, 8), "hover frame preserves click");
    if (failures) return 1;
    std::puts("Input safety tests passed");
    return 0;
}
