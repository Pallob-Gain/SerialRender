#pragma once

#include <Arduino.h>
#include <DevicePacketParser.h>
#include <memory>

// Call all methods from one task. The upstream callback API permits one active
// SerialRender instance per firmware image. No method is safe to call in an ISR.
class SerialRender {
 public:
  static constexpr size_t MaxChannels = 16;
  static constexpr size_t MaxSamples = 1024;
  static constexpr size_t LegacyMaxSamples = 256;
  static constexpr size_t MaxTextBytes = 63;
  static constexpr size_t MaxConsoleBytes = 256;
  static constexpr size_t MaxPayloadBytes = 22 + 4 * MaxSamples;

  struct TransferStats {
    uint64_t sampleBatches = 0;
    uint64_t samples = 0;
    uint64_t compressedBatches = 0;
    uint64_t compressionAttempts = 0;
    uint64_t rawPayloadBytes = 0;
    uint64_t sentPayloadBytes = 0;
    uint64_t encodeMicros = 0;
    uint64_t wireBytes = 0;
  };

  SerialRender() = default;
  ~SerialRender();
  SerialRender(const SerialRender&) = delete;
  SerialRender& operator=(const SerialRender&) = delete;

  // Initialize the supplied Stream beforehand (for example Serial.begin()).
  // sessionId == 0 generates a boot identifier using esp_random().
  bool begin(Stream& stream, const char* deviceName, uint32_t sessionId = 0);
  void end();
  bool addChannel(uint16_t id, const char* name, const char* unit = "");
  void poll(size_t maxBytes = 256);
  bool announce();
  bool sample(uint16_t channelId, uint64_t timestampUs, float value);
  bool samples(uint16_t channelId, uint64_t startUs, uint32_t intervalUs,
               const float* values, size_t count);
  // Subscription state is independent of the legacy explicit SRS/SRP controls.
  bool channelEnabled(uint16_t channelId) const;
  // Changes on subscription transitions and begin(), allowing buffers to discard
  // data collected before a disable/enable cycle even between helper calls.
  uint32_t channelGeneration(uint16_t channelId) const;
  bool compressionEnabled() const { return compressionEnabled_; }
  const TransferStats& transferStats() const { return transferStats_; }
  void resetTransferStats() { transferStats_ = TransferStats{}; }
  // Register after begin(). Names are three uppercase ASCII letters/digits;
  // built-in SRH/SRS/SRP/SRE/SRD/SRC names cannot be replaced. Callbacks run in poll().
  bool onCommand(const char* name, void (*callback)());
  bool onCommand(const char* name, void (*callback)(String));
  // Send a framed console response, preferably after returning from callbacks.
  bool sendConsole(const char* message);
  bool streaming() const { return streaming_; }
  uint32_t transmissionFailures() const { return transmissionFailures_; }
  static uint64_t nowMicros();

 private:
  struct Channel {
    uint16_t id = 0;
    char name[MaxTextBytes + 1] = {};
    char unit[MaxTextBytes + 1] = {};
    uint32_t sequence = 0;
    bool enabled = true;
    bool subscriptionPending = false;
    uint32_t generation = 0;
    uint64_t compressionRetryAfterUs = 0;
  };

  static SerialRender* active_;
  static void capture(const uint8_t* data, uint16_t length);
  static void onHello();
  static void onStart();
  static void onPause();
  static void onEnable(String value);
  static void onDisable(String value);
  static void onCompression(String value);
  void setSubscription(const String& value, bool enabled);
  bool sendSubscription(Channel& channel);
  bool sendTransfer();
  bool transmit(size_t length);
  Channel* findChannel(uint16_t id);

  Stream* stream_ = nullptr;
  std::unique_ptr<DevicePacketParser> parser_;
  Channel channels_[MaxChannels];
  size_t channelCount_ = 0;
  char deviceName_[MaxTextBytes + 1] = {};
  uint8_t payload_[MaxPayloadBytes] = {};
  uint32_t sessionId_ = 0;
  uint32_t transmissionFailures_ = 0;
  TransferStats transferStats_;
  bool denseNegotiated_ = false;
  bool compressionEnabled_ = false;
  bool transferPending_ = false;
  bool streaming_ = false;
  bool defaultEnabled_ = true;
  bool announcePending_ = false;
  bool transmitOk_ = true;
};
