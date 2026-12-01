#include <jni.h>
#include <cstring>
#include <memory>

#include "gigaam_v4.h"

namespace {

class UtfPath {
public:
    UtfPath(JNIEnv *env, jstring path) : env(env), path(path), value(env->GetStringUTFChars(path, nullptr)) {}
    ~UtfPath() { if (value) env->ReleaseStringUTFChars(path, value); }
    const char *get() const { return value; }
private:
    JNIEnv *env;
    jstring path;
    const char *value;
};

jbyteArray utf8_bytes(JNIEnv *env, const char *text) {
    if (!text) return nullptr;
    const auto size = static_cast<jsize>(std::strlen(text));
    auto bytes = env->NewByteArray(size);
    if (bytes && size > 0) {
        env->SetByteArrayRegion(bytes, 0, size, reinterpret_cast<const jbyte *>(text));
    }
    return bytes;
}

void recognition_error(JNIEnv *env) {
    const auto exception = env->FindClass("java/lang/IllegalStateException");
    if (exception) env->ThrowNew(exception, "GigaAM v4 decoding failed");
}

}

extern "C" JNIEXPORT jlong JNICALL
Java_com_handy_voice_GigaAmV4Native_nativeOpen(JNIEnv *env, jobject, jstring encoder, jstring decoder,
                                       jstring joiner, jstring tokens) {
    const UtfPath enc(env, encoder);
    if (!enc.get()) return 0;
    const UtfPath dec(env, decoder);
    if (!dec.get()) return 0;
    const UtfPath join(env, joiner);
    if (!join.get()) return 0;
    const UtfPath tok(env, tokens);
    if (!tok.get()) return 0;
    return reinterpret_cast<jlong>(sf_gigaam_v4_create(enc.get(), dec.get(), join.get(), tok.get()));
}

extern "C" JNIEXPORT void JNICALL
Java_com_handy_voice_GigaAmV4Native_nativeAccept(JNIEnv *env, jobject, jlong session, jfloatArray pcm,
                                         jint sample_rate) {
    const jsize count = env->GetArrayLength(pcm);
    auto *samples = env->GetFloatArrayElements(pcm, nullptr);
    if (!samples) return;
    const auto ok = sf_gigaam_v4_accept(reinterpret_cast<void *>(session), samples, count, sample_rate);
    env->ReleaseFloatArrayElements(pcm, samples, JNI_ABORT);
    if (!ok) recognition_error(env);
}

extern "C" JNIEXPORT void JNICALL
Java_com_handy_voice_GigaAmV4Native_nativeFinish(JNIEnv *env, jobject, jlong session) {
    if (!sf_gigaam_v4_finish(reinterpret_cast<void *>(session))) recognition_error(env);
}

extern "C" JNIEXPORT jbyteArray JNICALL
Java_com_handy_voice_GigaAmV4Native_nativeText(JNIEnv *env, jobject, jlong session) {
    // The Sherpa result is UTF-8. Decode it in Kotlin instead of passing
    // standard UTF-8 into JNI's modified UTF-8 NewStringUTF contract.
    const std::unique_ptr<char, decltype(&sf_gigaam_v4_free_text)> text(
        sf_gigaam_v4_text(reinterpret_cast<void *>(session)), &sf_gigaam_v4_free_text);
    return utf8_bytes(env, text.get());
}

extern "C" JNIEXPORT jbyteArray JNICALL
Java_com_handy_voice_GigaAmV4Native_nativeTimed(JNIEnv *env, jobject, jlong session) {
    const std::unique_ptr<const char, decltype(&sf_gigaam_v4_free_json)> json(
        sf_gigaam_v4_json(reinterpret_cast<void *>(session)), &sf_gigaam_v4_free_json);
    return utf8_bytes(env, json.get());
}

extern "C" JNIEXPORT void JNICALL
Java_com_handy_voice_GigaAmV4Native_nativeClose(JNIEnv *, jobject, jlong session) {
    sf_gigaam_v4_destroy(reinterpret_cast<void *>(session));
}
