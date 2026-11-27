#include <SerialRender.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// Synthetic transport benchmark: UART0 at 921600 baud. This is not a sensor
// acquisition example. Larger baud rates do not increase native USB CDC speed.
SerialRender telemetry;
constexpr size_t BatchSamples = 256;
constexpr uint32_t BaudRate = 921600;
uint32_t samplePeriodUs = 100; // Requested 10,000 samples/s/channel, 3 channels.
uint64_t nextBatchUs = 0;
uint64_t statsStartedUs = 0;
uint64_t missedBatches = 0;
uint32_t randomState = 0x12345678;
uint8_t pattern = 0; // 0 ADC/ramp, 1 sine, 2 noise, 3 flatline.
bool ready = false;
bool reportPending = false;
bool resetPending = false;
String replyPending;

void reportStats() { reportPending = true; }
void resetStats() { resetPending = true; }
void echo(String value) { replyPending = value; }
void setPattern(String value) {
  if (value.length() != 1 || value[0] < '0' || value[0] > '3') {
    replyPending = "PAT expects 0 ADC/ramp, 1 sine, 2 noise, or 3 flatline";
    return;
  }
  pattern = value[0] - '0';
  replyPending = String("Pattern: ") + String(pattern);
}
void setRate(String value) {
  char* end = nullptr;
  const unsigned long requested = strtoul(value.c_str(), &end, 10);
  if (end == value.c_str() || *end != '\0' || requested < 100 || requested > 50000) {
    replyPending = "RAT expects 100..50000 samples/s/channel";
    return;
  }
  samplePeriodUs = 1000000UL / requested;
  nextBatchUs = 0;
  replyPending = String("Period us: ") + String(samplePeriodUs);
}

void setup() {
  Serial.begin(BaudRate);
  ready = telemetry.addChannel(0, "Dense A", "") &&
          telemetry.addChannel(1, "Dense B", "") &&
          telemetry.addChannel(2, "Dense C", "") &&
          telemetry.begin(Serial, "ESP32-S3 high density");
  if (ready) ready = telemetry.onCommand("HST", reportStats) &&
                     telemetry.onCommand("HRS", resetStats) &&
                     telemetry.onCommand("PAT", setPattern) &&
                     telemetry.onCommand("RAT", setRate) &&
                     telemetry.onCommand("ECH", echo);
  statsStartedUs = SerialRender::nowMicros();
}

void loop() {
  if (!ready) { delay(100); return; }
  telemetry.poll();
  if (resetPending) {
    resetPending = false;
    telemetry.resetTransferStats();
    statsStartedUs = SerialRender::nowMicros();
    missedBatches = 0;
  }
  if (reportPending) {
    reportPending = false;
    const auto stats = telemetry.transferStats();
    char text[256];
    snprintf(text, sizeof(text),
        "HST elapsed_us=%llu samples=%llu batches=%llu compressed=%llu attempts=%llu raw=%llu payload=%llu wire=%llu encode_us=%llu missed=%llu pattern=%u period_us=%lu",
        static_cast<unsigned long long>(SerialRender::nowMicros() - statsStartedUs),
        static_cast<unsigned long long>(stats.samples),
        static_cast<unsigned long long>(stats.sampleBatches),
        static_cast<unsigned long long>(stats.compressedBatches),
        static_cast<unsigned long long>(stats.compressionAttempts),
        static_cast<unsigned long long>(stats.rawPayloadBytes),
        static_cast<unsigned long long>(stats.sentPayloadBytes),
        static_cast<unsigned long long>(stats.wireBytes),
        static_cast<unsigned long long>(stats.encodeMicros),
        static_cast<unsigned long long>(missedBatches), pattern,
        static_cast<unsigned long>(samplePeriodUs));
    telemetry.sendConsole(text);
  }
  if (replyPending.length() != 0) {
    telemetry.sendConsole(replyPending.c_str());
    replyPending = "";
  }
  if (!telemetry.streaming()) { nextBatchUs = 0; delay(1); return; }
  const uint64_t now = SerialRender::nowMicros();
  const uint64_t period = static_cast<uint64_t>(samplePeriodUs) * BatchSamples;
  if (nextBatchUs == 0) nextBatchUs = now + period;
  if (now < nextBatchUs) { delay(1); return; }
  const uint64_t startUs = nextBatchUs - (BatchSamples - 1) * samplePeriodUs;
  for (uint16_t channel = 0; channel < 3; ++channel) {
    if (!telemetry.channelEnabled(channel)) continue;
    float values[BatchSamples];
    for (size_t i = 0; i < BatchSamples; ++i) {
      const uint64_t index = (startUs + i * samplePeriodUs) / samplePeriodUs;
      if (pattern == 0) values[i] = static_cast<float>((index + channel * 32) % 4096);
      else if (pattern == 1) values[i] = sinf(static_cast<float>(index * 0.003 + channel));
      else if (pattern == 2) {
        randomState ^= randomState << 13;
        randomState ^= randomState >> 17;
        randomState ^= randomState << 5;
        // Deterministic finite binary32 patterns with little bitwise correlation.
        const uint32_t bits = (randomState & 0x807fffffU) | ((randomState % 254 + 1) << 23);
        memcpy(&values[i], &bits, sizeof(bits));
      } else values[i] = 3.3f + channel;
    }
    telemetry.samples(channel, startUs, samplePeriodUs, values, BatchSamples);
  }
  nextBatchUs += period;
  const uint64_t afterSend = SerialRender::nowMicros();
  if (nextBatchUs <= afterSend) {
    const uint64_t skipped = (afterSend - nextBatchUs) / period + 1;
    missedBatches += skipped;
    nextBatchUs += skipped * period;
  }
}
