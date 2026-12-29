#pragma once
#include <cstddef>
#include <cstdint>

namespace wind::input
{
// A request is not an order to toggle. Only the foreground TSF thread knows
// its current toggle state. Subtraction intentionally allows GetTickCount wrap.
constexpr bool MayCancelCaps(bool foreground, bool capsOn, bool keyHeld,
                             std::uint32_t now, std::uint32_t issued,
                             std::uint32_t expectedEpoch, std::uint32_t currentEpoch)
{
    return expectedEpoch != 0 && expectedEpoch == currentEpoch && issued != 0
        && foreground && capsOn && !keyHeld && now - issued <= 300u;
}
// Every queued write requires the same foreground session and document
// identity. A null identity means the original editor cannot be proven.
constexpr bool SameTarget(std::uint32_t expected, std::uint32_t current,
                          const void* captured, const void* active, bool foreground)
{
    return expected != 0 && expected == current && captured && captured == active && foreground;
}
enum class CommitResult { Failed, Partial, Complete, Queued };

constexpr CommitResult WriteResult(bool textWritten, bool ended)
{
    if (!textWritten) return CommitResult::Failed;
    return ended ? CommitResult::Complete : CommitResult::Partial;
}

constexpr CommitResult BatchResult(std::size_t sent, std::size_t requested)
{
    return sent == requested ? CommitResult::Complete
                             : (sent == 0 ? CommitResult::Failed : CommitResult::Partial);
}

constexpr bool ShouldRetry(bool sameTarget, bool pendingComposition, CommitResult result)
{
    // An orphaned composition may already have been finalized by the host.
    return sameTarget && !pendingComposition && result == CommitResult::Failed;
}

constexpr CommitResult SessionResult(bool ran, CommitResult result, bool acceptedAsync)
{
    return ran ? result : (acceptedAsync ? CommitResult::Queued : CommitResult::Failed);
}
} // namespace wind::input
