#include <SerialRender.h>
#include <math.h>
#include <stdlib.h>

SerialRender telemetry;
constexpr uint64_t SamplePeriodUs = 10000;  // 100 samples/s/channel.
constexpr size_t BatchSamples = 10;
constexpr uint64_t BatchPeriodUs = SamplePeriodUs * BatchSamples;
uint64_t nextBatchUs = 0;
bool ready = false;
double frequencyHz = 1.0;
String pendingConsole;

void echoCommand(String value) { pendingConsole = value; }

// Try FRQ=2 from the desktop Device commands tab. The callback runs inside
// poll(); defer transmission until it returns to avoid nesting parser work.
void setFrequency(String value) {
  char* end = nullptr;
  const double requested = strtod(value.c_str(), &end);
  if (end == value.c_str() || *end != '\0' || !isfinite(requested) ||
      requested < 0.1 || requested > 20.0) {
    pendingConsole = "FRQ expects a frequency from 0.1 to 20 Hz";
    return;
  }
  frequencyHz = requested;
  pendingConsole = String("Frequency: ") + String(frequencyHz, 2) + " Hz";
}

void setup() {
  Serial.begin(115200);
  // Allow USB CDC enumeration, but also run with no host attached.
  const uint32_t waitStarted = millis();
  while (!Serial && millis() - waitStarted < 3000) delay(10);

  ready = telemetry.addChannel(0, "Sine", "V") &&
          telemetry.addChannel(1, "Cosine", "V") &&
          telemetry.addChannel(2, "Triangle", "V") &&
          telemetry.begin(Serial, "ESP32-S3 SerialRender demo");
  if (ready) ready = telemetry.onCommand("FRQ", setFrequency) &&
                     telemetry.onCommand("ECH", echoCommand);
  // Do not print debug text to the same Stream as Packet Device traffic.
}

void loop() {
  if (!ready) {
    delay(100);
    return;
  }
  telemetry.poll();
  if (pendingConsole.length() != 0) {
    telemetry.sendConsole(pendingConsole.c_str());
    pendingConsole = "";
  }
  const uint64_t now = SerialRender::nowMicros();
  if (!telemetry.streaming()) {
    nextBatchUs = 0;
    delay(1);
    return;
  }
  if (nextBatchUs == 0) nextBatchUs = now + BatchPeriodUs;
  if (now >= nextBatchUs) {
    // These are synthetic waveforms evaluated at exact, evenly spaced device
    // times. Real sensors should fill batches in their acquisition task.
    const uint64_t startUs = nextBatchUs - (BatchSamples - 1) * SamplePeriodUs;
    for (uint16_t channel = 0; channel < 3; ++channel) {
      // No sampling or transmission work is done for disabled channels. The
      // wrapper also checks this flag, so callers cannot accidentally send one.
      if (!telemetry.channelEnabled(channel)) continue;
      float values[BatchSamples];
      for (size_t i = 0; i < BatchSamples; ++i) {
        const double cycles = frequencyHz *
            static_cast<double>(startUs + i * SamplePeriodUs) / 1000000.0;
        if (channel == 0)
          values[i] = sinf(static_cast<float>(cycles * 6.283185307179586));
        else if (channel == 1)
          values[i] = cosf(static_cast<float>(cycles * 6.283185307179586));
        else {
          const float phase = static_cast<float>(fmod(cycles, 1.0));
          values[i] = 1.0f - 4.0f * fabsf(phase - 0.5f);
        }
      }
      telemetry.samples(channel, startUs, SamplePeriodUs, values, BatchSamples);
    }
    nextBatchUs += BatchPeriodUs;
    if (nextBatchUs <= now) nextBatchUs = now + BatchPeriodUs;
  }
  delay(1);
}
