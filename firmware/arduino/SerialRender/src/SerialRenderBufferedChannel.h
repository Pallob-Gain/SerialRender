#pragma once

#include "SerialRender.h"
#include <cmath>

// Optional, fixed-memory batch accumulator. Use one per channel from the same
// task as SerialRender. Timestamps must be the actual measurement times.
// Call flushIfDue(nowMicros()) even while no new measurement is ready.
template <size_t Capacity = 128>
class SerialRenderBufferedChannel {
  static_assert(Capacity > 0 && Capacity <= SerialRender::MaxSamples,
                "batch capacity must be 1..1024");
 public:
  SerialRenderBufferedChannel(SerialRender& device, uint16_t channelId,
                              uint32_t maximumLatencyUs = 10000)
      : device_(device), id_(channelId), maximumLatencyUs_(maximumLatencyUs),
        generation_(device.channelGeneration(channelId)) {}

  bool push(uint64_t timestampUs, float value) {
    if (!synchronize() || !std::isfinite(value)) return false;
    if (count_ != 0) {
      if (timestampUs <= lastUs_) return false;
      const uint64_t interval = timestampUs - lastUs_;
      const bool irregular = interval > UINT32_MAX ||
          (count_ > 1 && interval != intervalUs_);
      const bool expired = timestampUs - startUs_ >= maximumLatencyUs_;
      if (irregular || expired) {
        if (!flush()) return false;
      } else if (count_ == 1) {
        intervalUs_ = static_cast<uint32_t>(interval);
      }
    }
    if (count_ == 0) {
      startUs_ = timestampUs;
      intervalUs_ = 0;
    }
    lastUs_ = timestampUs;
    values_[count_++] = value;
    return count_ == Capacity ? flush() : true;
  }

  bool flushIfDue(uint64_t nowUs) {
    if (!synchronize()) return true; // Disabling clears pending values.
    if (count_ == 0 || nowUs < startUs_ || nowUs - startUs_ < maximumLatencyUs_)
      return true;
    return flush();
  }

  bool flush() {
    if (!synchronize() || count_ == 0) return true;
    const size_t count = count_;
    count_ = 0;
    // A failed send is not retried: a partial write may already be on the wire.
    return device_.samples(id_, startUs_, intervalUs_, values_, count);
  }

  void clear() { count_ = 0; }
  size_t pending() const { return count_; }

 private:
  bool synchronize() {
    const uint32_t current = device_.channelGeneration(id_);
    if (current != generation_) {
      count_ = 0;
      generation_ = current;
    }
    if (!device_.streaming() || !device_.channelEnabled(id_)) {
      count_ = 0;
      return false;
    }
    return true;
  }

  SerialRender& device_;
  uint16_t id_;
  uint32_t maximumLatencyUs_;
  uint32_t generation_;
  float values_[Capacity] = {};
  size_t count_ = 0;
  uint64_t startUs_ = 0;
  uint64_t lastUs_ = 0;
  uint32_t intervalUs_ = 0;
};
