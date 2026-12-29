#pragma once
#include <cstdint>

namespace wind::caret
{
// Screen coordinates are signed. Reject a failed conversion and a point
// outside all actual monitors, not a particular quadrant or the origin.
constexpr bool UsableGuiCaret(bool sameThread, bool sameEditor, bool converted,
                              long height, bool onMonitor)
{
    return sameThread && sameEditor && converted && height > 0 && onMonitor;
}

constexpr bool MayReuse(std::uintptr_t owner, std::uintptr_t focus,
                        std::uint32_t epoch, std::uint32_t currentEpoch,
                        std::uint64_t ageMs, bool sameBounds, bool onMonitor)
{
    return owner != 0 && owner == focus && epoch == currentEpoch && ageMs <= 300 &&
           sameBounds && onMonitor;
}
} // namespace wind::caret
