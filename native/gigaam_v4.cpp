#include "gigaam_v4.h"
#include "c-api.h"
#include <stdlib.h>
#include <string.h>

typedef struct {
  const SherpaOnnxOnlineRecognizer *recognizer;
  const SherpaOnnxOnlineStream *stream;
} GigaAmSession;

void *sf_gigaam_v4_create(const char *encoder, const char *decoder,
                         const char *joiner, const char *tokens) {
  SherpaOnnxOnlineRecognizerConfig config = {};
  config.feat_config.sample_rate = 16000;
  config.feat_config.feature_dim = 64;
  config.model_config.transducer.encoder = encoder;
  config.model_config.transducer.decoder = decoder;
  config.model_config.transducer.joiner = joiner;
  config.model_config.tokens = tokens;
  config.model_config.num_threads = 3;
  config.model_config.provider = "cpu";
  config.model_config.model_type = "gigaam_v4";
  config.decoding_method = "greedy_search";
  config.enable_endpoint = 0;

  auto *session = static_cast<GigaAmSession *>(calloc(1, sizeof(GigaAmSession)));
  if (!session) return NULL;
  try {
    session->recognizer = SherpaOnnxCreateOnlineRecognizer(&config);
    if (session->recognizer) {
      session->stream = SherpaOnnxCreateOnlineStream(session->recognizer);
    }
  } catch (...) {
    sf_gigaam_v4_destroy(session);
    return nullptr;
  }
  if (!session->stream) {
    sf_gigaam_v4_destroy(session);
    return NULL;
  }
  return session;
}

static void decode(GigaAmSession *session) {
  while (SherpaOnnxIsOnlineStreamReady(session->recognizer, session->stream)) {
    SherpaOnnxDecodeOnlineStream(session->recognizer, session->stream);
  }
}

int32_t sf_gigaam_v4_accept(void *handle, const float *pcm, int32_t count,
                           int32_t rate) {
  auto *session = static_cast<GigaAmSession *>(handle);
  try {
    SherpaOnnxOnlineStreamAcceptWaveform(session->stream, rate, pcm, count);
    decode(session);
    return 1;
  } catch (...) {
    return 0;
  }
}

int32_t sf_gigaam_v4_finish(void *handle) {
  auto *session = static_cast<GigaAmSession *>(handle);
  try {
    SherpaOnnxOnlineStreamInputFinished(session->stream);
    decode(session);
    return 1;
  } catch (...) {
    return 0;
  }
}

char *sf_gigaam_v4_text(void *handle) {
  auto *session = static_cast<GigaAmSession *>(handle);
  try {
    const SherpaOnnxOnlineRecognizerResult *result =
        SherpaOnnxGetOnlineStreamResult(session->recognizer, session->stream);
    if (!result) return nullptr;
    char *copy = nullptr;
    if (result->text) {
      size_t len = strlen(result->text) + 1;
      copy = static_cast<char *>(malloc(len));
      if (copy) memcpy(copy, result->text, len);
    }
    SherpaOnnxDestroyOnlineRecognizerResult(result);
    return copy;
  } catch (...) {
    return nullptr;
  }
}

void sf_gigaam_v4_free_text(char *text) { free(text); }

const char *sf_gigaam_v4_json(void *handle) {
  auto *session = static_cast<GigaAmSession *>(handle);
  try {
    return SherpaOnnxGetOnlineStreamResultAsJson(session->recognizer, session->stream);
  } catch (...) {
    return nullptr;
  }
}

void sf_gigaam_v4_free_json(const char *json) {
  SherpaOnnxDestroyOnlineStreamResultJson(json);
}

void sf_gigaam_v4_destroy(void *handle) {
  auto *session = static_cast<GigaAmSession *>(handle);
  if (!session) return;
  if (session->stream) SherpaOnnxDestroyOnlineStream(session->stream);
  if (session->recognizer) SherpaOnnxDestroyOnlineRecognizer(session->recognizer);
  free(session);
}
