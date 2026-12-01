#include <jni.h>
#include <nemo_speech/diar.h>
#include <limits>
#include <memory>
#include <vector>

namespace {
struct Session {
    nemo_speech_diar_model* model = nullptr;
    nemo_speech_diar_stream* stream = nullptr;
    ~Session() {
        if (stream) nemo_speech_diar_stream_close(stream);
        if (model) nemo_speech_diar_destroy(model);
    }
};

bool ok(JNIEnv* env, nemo_speech_asr_status status) {
    if (status == NEMO_SPEECH_ASR_OK) return true;
    env->ThrowNew(env->FindClass("java/lang/IllegalStateException"), nemo_speech_asr_last_error());
    return false;
}
}

extern "C" JNIEXPORT jlong JNICALL
Java_com_handy_voice_Nemotron_open(JNIEnv* env, jobject, jstring path) {
    auto session = std::make_unique<Session>();
    const char* filename = env->GetStringUTFChars(path, nullptr);
    if (!filename) return 0;
    nemo_speech_diar_model_config cfg{};
    cfg.size = sizeof(cfg);
    cfg.gpu = -1;
    cfg.model_path = filename;
    cfg.preset = "v3-offline";
    cfg.left_context_frames = -1;
    const auto status = nemo_speech_diar_create(&cfg, &session->model);
    env->ReleaseStringUTFChars(path, filename);
    if (!ok(env, status) || !ok(env, nemo_speech_diar_stream_open(session->model, &session->stream))) return 0;
    return reinterpret_cast<jlong>(session.release());
}

extern "C" JNIEXPORT void JNICALL
Java_com_handy_voice_Nemotron_push(JNIEnv* env, jobject, jlong handle, jfloatArray audio) {
    auto* session = reinterpret_cast<Session*>(handle);
    const jsize count = env->GetArrayLength(audio);
    jfloat* samples = env->GetFloatArrayElements(audio, nullptr);
    if (!samples) return;
    const auto status = nemo_speech_diar_stream_push_f32(session->stream, samples, count, 16000);
    env->ReleaseFloatArrayElements(audio, samples, JNI_ABORT);
    ok(env, status);
}

extern "C" JNIEXPORT jfloatArray JNICALL
Java_com_handy_voice_Nemotron_finish(JNIEnv* env, jobject, jlong handle) {
    auto* stream = reinterpret_cast<Session*>(handle)->stream;
    if (!ok(env, nemo_speech_diar_stream_finish(stream))) return nullptr;
    size_t count = 0;
    if (!ok(env, nemo_speech_diar_segments(stream, nullptr, nullptr, 0, &count))) return nullptr;
    if (count > std::numeric_limits<jsize>::max() / 3) {
        env->ThrowNew(env->FindClass("java/lang/IllegalStateException"), "Too many speaker turns");
        return nullptr;
    }
    auto result = env->NewFloatArray(static_cast<jsize>(count * 3));
    if (!result || count == 0) return result;
    std::vector<nemo_speech_diar_segment> turns(count);
    if (!ok(env, nemo_speech_diar_segments(stream, nullptr, turns.data(), turns.size(), &count))) return nullptr;
    std::vector<float> values;
    values.reserve(count * 3);
    for (const auto& turn : turns) {
        values.push_back(static_cast<float>(turn.start_time));
        values.push_back(static_cast<float>(turn.end_time));
        values.push_back(static_cast<float>(turn.speaker - 1));
    }
    env->SetFloatArrayRegion(result, 0, static_cast<jsize>(values.size()), values.data());
    return result;
}

extern "C" JNIEXPORT void JNICALL
Java_com_handy_voice_Nemotron_close(JNIEnv*, jobject, jlong handle) {
    delete reinterpret_cast<Session*>(handle);
}
