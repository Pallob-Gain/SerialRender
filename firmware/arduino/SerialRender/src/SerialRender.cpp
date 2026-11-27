#include "SerialRender.h"

#include <cmath>
#include <cstring>
#include <esp_system.h>
#include <esp_timer.h>
#include <limits>

namespace {
constexpr uint8_t Version = 1;
constexpr uint8_t Hello = 1;
constexpr uint8_t ChannelDescription = 2;
constexpr uint8_t SampleBatch = 3;
constexpr uint8_t Subscription = 4;
constexpr uint8_t CompressedSamples = 5;
constexpr uint8_t Transfer = 6;

// Reject invalid UTF-8 instead of emitting metadata the host cannot decode.
bool validText(const char* text, bool allowEmpty,
               size_t maximum = SerialRender::MaxTextBytes) {
  if (!text) return false;
  const size_t length = strnlen(text, maximum + 1);
  if (length > maximum || (!allowEmpty && length == 0))
    return false;
  for (size_t i = 0; i < length;) {
    const uint8_t first = static_cast<uint8_t>(text[i++]);
    if (first < 0x80) continue;
    size_t continuation;
    uint32_t point;
    uint32_t minimum;
    if (first >= 0xC2 && first <= 0xDF) {
      continuation = 1; point = first & 0x1F; minimum = 0x80;
    } else if (first >= 0xE0 && first <= 0xEF) {
      continuation = 2; point = first & 0x0F; minimum = 0x800;
    } else if (first >= 0xF0 && first <= 0xF4) {
      continuation = 3; point = first & 0x07; minimum = 0x10000;
    } else {
      return false;
    }
    if (continuation > length - i) return false;
    for (size_t j = 0; j < continuation; ++j) {
      const uint8_t next = static_cast<uint8_t>(text[i++]);
      if ((next & 0xC0) != 0x80) return false;
      point = (point << 6) | (next & 0x3F);
    }
    if (point < minimum || point > 0x10FFFF ||
        (point >= 0xD800 && point <= 0xDFFF)) return false;
  }
  return true;
}

bool validCommand(const char* name) {
  if (!name || strnlen(name, 4) != 3) return false;
  for (size_t i = 0; i < 3; ++i)
    if (!((name[i] >= 'A' && name[i] <= 'Z') ||
          (name[i] >= '0' && name[i] <= '9'))) return false;
  return std::strcmp(name, "SRH") && std::strcmp(name, "SRS") &&
         std::strcmp(name, "SRP") && std::strcmp(name, "SRE") &&
         std::strcmp(name, "SRD") && std::strcmp(name, "SRC");
}

void put16(uint8_t* destination, uint16_t value) {
  destination[0] = static_cast<uint8_t>(value);
  destination[1] = static_cast<uint8_t>(value >> 8);
}

void put32(uint8_t* destination, uint32_t value) {
  for (size_t i = 0; i < 4; ++i)
    destination[i] = static_cast<uint8_t>(value >> (8 * i));
}

void put64(uint8_t* destination, uint64_t value) {
  for (size_t i = 0; i < 8; ++i)
    destination[i] = static_cast<uint8_t>(value >> (8 * i));
}
}  // namespace

SerialRender* SerialRender::active_ = nullptr;

SerialRender::~SerialRender() { end(); }

bool SerialRender::begin(Stream& stream, const char* deviceName,
                         uint32_t sessionId) {
  if (active_ != nullptr || parser_ || !validText(deviceName, false))
    return false;
  // Construct after the Arduino/FreeRTOS runtime is initialized, not globally.
  parser_ = std::make_unique<DevicePacketParser>(2048);
  stream_ = &stream;
  std::strcpy(deviceName_, deviceName);
  sessionId_ = sessionId == 0 ? esp_random() : sessionId;
  defaultEnabled_ = true;
  denseNegotiated_ = false;
  compressionEnabled_ = false;
  transferPending_ = false;
  resetTransferStats();
  for (size_t i = 0; i < channelCount_; ++i) {
    channels_[i].sequence = 0;
    channels_[i].enabled = true;
    channels_[i].subscriptionPending = false;
    ++channels_[i].generation;
    channels_[i].compressionRetryAfterUs = 0;
  }
  streaming_ = true;
  announcePending_ = true;
  transmissionFailures_ = 0;
  active_ = this;
  parser_->setBufferMode(true);
  parser_->setVerifyCRC(true);
  parser_->setInitialCRC(0x0000);
  parser_->setStreamCaptureCallback(capture);
  parser_->onReceive("SRH", onHello);
  parser_->onReceive("SRS", onStart);
  parser_->onReceive("SRP", onPause);
  parser_->onReceive("SRE", onEnable);
  parser_->onReceive("SRD", onDisable);
  parser_->onReceive("SRC", onCompression);
  return true;
}

void SerialRender::end() {
  streaming_ = false;
  announcePending_ = false;
  if (active_ == this) active_ = nullptr;
  parser_.reset();
  stream_ = nullptr;
}

SerialRender::Channel* SerialRender::findChannel(uint16_t id) {
  for (size_t i = 0; i < channelCount_; ++i)
    if (channels_[i].id == id) return &channels_[i];
  return nullptr;
}

bool SerialRender::addChannel(uint16_t id, const char* name, const char* unit) {
  if (channelCount_ == MaxChannels || findChannel(id) ||
      !validText(name, false) || !validText(unit, true)) return false;
  Channel& channel = channels_[channelCount_++];
  channel.id = id;
  std::strcpy(channel.name, name);
  std::strcpy(channel.unit, unit);
  channel.sequence = 0;
  channel.enabled = defaultEnabled_;
  channel.subscriptionPending = false;
  if (parser_) announcePending_ = true;
  return true;
}

void SerialRender::poll(size_t maxBytes) {
  if (!parser_ || !stream_) return;
  uint8_t incoming[64];
  size_t processed = 0;
  while (processed < maxBytes && stream_->available() > 0) {
    size_t count = 0;
    while (count < sizeof(incoming) && processed + count < maxBytes &&
           stream_->available() > 0) {
      const int value = stream_->read();
      if (value < 0) break;
      incoming[count++] = static_cast<uint8_t>(value);
    }
    if (count == 0) break;
    parser_->processBytes(incoming, count);
    processed += count;
  }
  if (announcePending_) {
    announcePending_ = false;
    announce();
  }
  for (size_t i = 0; i < channelCount_; ++i)
    if (channels_[i].subscriptionPending) sendSubscription(channels_[i]);
  if (transferPending_) sendTransfer();
}

bool SerialRender::announce() {
  if (!parser_) return false;
  payload_[0] = Version;
  payload_[1] = Hello;
  put32(payload_ + 2, sessionId_);
  const size_t nameLength = std::strlen(deviceName_);
  payload_[6] = static_cast<uint8_t>(nameLength);
  std::memcpy(payload_ + 7, deviceName_, nameLength);
  bool ok = transmit(7 + nameLength);
  for (size_t i = 0; i < channelCount_; ++i) {
    Channel& channel = channels_[i];
    const size_t channelNameLength = std::strlen(channel.name);
    const size_t unitLength = std::strlen(channel.unit);
    payload_[0] = Version;
    payload_[1] = ChannelDescription;
    put16(payload_ + 2, channel.id);
    payload_[4] = 1;  // IEEE-754 binary32.
    payload_[5] = static_cast<uint8_t>(channelNameLength);
    payload_[6] = static_cast<uint8_t>(unitLength);
    std::memcpy(payload_ + 7, channel.name, channelNameLength);
    std::memcpy(payload_ + 7 + channelNameLength, channel.unit, unitLength);
    if (!transmit(7 + channelNameLength + unitLength)) ok = false;
    if (!sendSubscription(channel)) ok = false;
  }
  if (!sendTransfer()) ok = false;
  return ok;
}

bool SerialRender::sample(uint16_t channelId, uint64_t timestampUs, float value) {
  return samples(channelId, timestampUs, 0, &value, 1);
}

bool SerialRender::samples(uint16_t channelId, uint64_t startUs,
                           uint32_t intervalUs, const float* values,
                           size_t count) {
  static_assert(sizeof(float) == 4 && std::numeric_limits<float>::is_iec559,
                "SerialRender requires IEEE-754 binary32 float");
  if (!parser_ || !streaming_ || !values || count == 0 || count > MaxSamples)
    return false;
  if (count > 1 && intervalUs == 0) return false;
  Channel* channel = findChannel(channelId);
  if (!channel || !channel->enabled) return false;
  const uint64_t span = static_cast<uint64_t>(intervalUs) * (count - 1);
  if (startUs > UINT64_MAX - span) return false;
  for (size_t i = 0; i < count; ++i)
    if (!std::isfinite(values[i])) return false;
  // Old hosts accept at most 256 samples. A modern host explicitly negotiates
  // either raw dense (SRC=0) or adaptive compressed (SRC=1) transfer.
  if (!denseNegotiated_ && count > LegacyMaxSamples) {
    for (size_t offset = 0; offset < count; offset += LegacyMaxSamples) {
      const size_t chunk = count - offset < LegacyMaxSamples
          ? count - offset : LegacyMaxSamples;
      if (!samples(channelId, startUs + static_cast<uint64_t>(offset) * intervalUs, intervalUs,
                   values + offset, chunk)) return false;
    }
    return true;
  }
  const uint64_t encodingStarted = nowMicros();
  payload_[0] = Version;
  payload_[1] = SampleBatch;
  // Count transmission attempts so a failed write produces a detectable gap.
  put32(payload_ + 2, channel->sequence++);
  put16(payload_ + 6, channelId);
  put64(payload_ + 8, startUs);
  put32(payload_ + 16, intervalUs);
  put16(payload_ + 20, static_cast<uint16_t>(count));
  const size_t rawLength = 22 + 4 * count;
  const size_t minimumSaving = (rawLength + 19) / 20 > 8
      ? (rawLength + 19) / 20 : 8;
  size_t length = rawLength;
  bool compressed = false;
  if (compressionEnabled_ && count > 1 && count + 26 <= rawLength - minimumSaving &&
      encodingStarted >= channel->compressionRetryAfterUs) {
    ++transferStats_.compressionAttempts;
    const size_t limit = rawLength - minimumSaving;
    payload_[22] = 1; // Lossless previous-float XOR, unsigned LEB128.
    uint32_t previous;
    std::memcpy(&previous, values, sizeof(previous));
    put32(payload_ + 23, previous);
    size_t position = 27;
    bool fits = true;
    for (size_t i = 1; i < count && fits; ++i) {
      uint32_t bits;
      std::memcpy(&bits, &values[i], sizeof(bits));
      uint32_t difference = bits ^ previous;
      previous = bits;
      do {
        if (position == limit) { fits = false; break; }
        uint8_t byte = static_cast<uint8_t>(difference & 0x7f);
        difference >>= 7;
        if (difference != 0) byte |= 0x80;
        payload_[position++] = byte;
      } while (difference != 0);
    }
    if (fits) {
      payload_[1] = CompressedSamples;
      length = position;
      compressed = true;
      channel->compressionRetryAfterUs = 0;
    } else {
      // Persistent noisy data should not pay the full codec cost every batch.
      // Retry after 100 ms so changes in signal compressibility are detected.
      channel->compressionRetryAfterUs = encodingStarted > UINT64_MAX - 100000
          ? UINT64_MAX : encodingStarted + 100000;
    }
  }
  if (!compressed) {
    for (size_t i = 0; i < count; ++i) {
      uint32_t bits;
      std::memcpy(&bits, &values[i], sizeof(bits));
      put32(payload_ + 22 + 4 * i, bits);
    }
  }
  ++transferStats_.sampleBatches;
  transferStats_.samples += count;
  transferStats_.compressedBatches += compressed ? 1 : 0;
  transferStats_.rawPayloadBytes += rawLength;
  transferStats_.sentPayloadBytes += length;
  transferStats_.encodeMicros += nowMicros() - encodingStarted;
  return transmit(length);
}

bool SerialRender::channelEnabled(uint16_t channelId) const {
  for (size_t i = 0; i < channelCount_; ++i)
    if (channels_[i].id == channelId) return channels_[i].enabled;
  return false;
}

uint32_t SerialRender::channelGeneration(uint16_t channelId) const {
  for (size_t i = 0; i < channelCount_; ++i)
    if (channels_[i].id == channelId) return channels_[i].generation;
  return 0;
}

bool SerialRender::onCommand(const char* name, void (*callback)()) {
  if (!parser_ || !callback || !validCommand(name)) return false;
  parser_->onReceive(name, callback);
  return true;
}

bool SerialRender::onCommand(const char* name, void (*callback)(String)) {
  if (!parser_ || !callback || !validCommand(name)) return false;
  parser_->onReceive(name, callback);
  return true;
}

bool SerialRender::sendConsole(const char* message) {
  if (!parser_ || !stream_ || !validText(message, true, MaxConsoleBytes))
    return false;
  transmitOk_ = true;
  parser_->restOutStr("console", message);
  if (!transmitOk_) ++transmissionFailures_;
  return transmitOk_;
}

bool SerialRender::sendSubscription(Channel& channel) {
  payload_[0] = Version;
  payload_[1] = Subscription;
  put16(payload_ + 2, channel.id);
  payload_[4] = channel.enabled ? 1 : 0;
  const bool ok = transmit(5);
  channel.subscriptionPending = !ok;
  return ok;
}

bool SerialRender::sendTransfer() {
  payload_[0] = Version;
  payload_[1] = Transfer;
  put16(payload_ + 2, MaxSamples);
  payload_[4] = 1;
  payload_[5] = compressionEnabled_ ? 1 : 0;
  const bool ok = transmit(6);
  transferPending_ = !ok;
  return ok;
}

uint64_t SerialRender::nowMicros() {
  return static_cast<uint64_t>(esp_timer_get_time());
}

bool SerialRender::transmit(size_t length) {
  if (!parser_ || !stream_ || length == 0 || length > sizeof(payload_))
    return false;
  transmitOk_ = true;
  parser_->restArrayOut<uint8_t>("sr", payload_, static_cast<uint16_t>(length));
  if (!transmitOk_) ++transmissionFailures_;
  return transmitOk_;
}

void SerialRender::capture(const uint8_t* data, uint16_t length) {
  if (!active_ || !active_->stream_ || !active_->transmitOk_) return;
  size_t written = 0;
  while (written < length) {
    const size_t count = active_->stream_->write(data + written, length - written);
    if (count == 0 || count > length - written) {
      active_->transmitOk_ = false;
      return;
    }
    written += count;
    active_->transferStats_.wireBytes += count;
  }
}

void SerialRender::onHello() {
  if (!active_) return;
  // A reconnecting old host must not inherit the previous host's dense codec.
  active_->denseNegotiated_ = false;
  active_->compressionEnabled_ = false;
  active_->announcePending_ = true;
}

void SerialRender::onStart() {
  if (!active_) return;
  active_->announcePending_ = true;
  active_->streaming_ = true;
}

void SerialRender::onPause() {
  if (!active_) return;
  if (active_->streaming_)
    for (size_t i = 0; i < active_->channelCount_; ++i) ++active_->channels_[i].generation;
  active_->streaming_ = false;
}

void SerialRender::onEnable(String value) {
  if (active_) active_->setSubscription(value, true);
}

void SerialRender::onDisable(String value) {
  if (active_) active_->setSubscription(value, false);
}

void SerialRender::onCompression(String value) {
  if (!active_ || value.length() != 1 || (value[0] != '0' && value[0] != '1')) return;
  active_->denseNegotiated_ = true;
  active_->compressionEnabled_ = value[0] == '1';
  for (size_t i = 0; i < active_->channelCount_; ++i)
    active_->channels_[i].compressionRetryAfterUs = 0;
  active_->transferPending_ = true;
}

void SerialRender::setSubscription(const String& value, bool enabled) {
  if (value.length() == 1 && value[0] == '*') {
    defaultEnabled_ = enabled;
    for (size_t i = 0; i < channelCount_; ++i) {
      if (channels_[i].enabled != enabled) ++channels_[i].generation;
      channels_[i].enabled = enabled;
      channels_[i].subscriptionPending = true;
    }
    return;
  }
  if (value.length() == 0 || value.length() > 5) return;
  uint32_t id = 0;
  for (size_t i = 0; i < value.length(); ++i) {
    if (value[i] < '0' || value[i] > '9') return;
    id = id * 10 + static_cast<uint32_t>(value[i] - '0');
  }
  if (id > UINT16_MAX) return;
  Channel* channel = findChannel(static_cast<uint16_t>(id));
  if (!channel) return;
  if (channel->enabled != enabled) ++channel->generation;
  channel->enabled = enabled;
  channel->subscriptionPending = true;
}
