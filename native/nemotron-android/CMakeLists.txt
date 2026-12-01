add_library(solflow_nemotron SHARED jni.cpp)
target_compile_features(solflow_nemotron PRIVATE cxx_std_17)
target_link_libraries(solflow_nemotron PRIVATE nemo_speech_asr_c log)
# Keep this copy of ggml and libc++ private alongside the app's other speech engines.
target_link_options(solflow_nemotron PRIVATE
    "LINKER:--exclude-libs,ALL"
    "LINKER:--version-script=${CMAKE_CURRENT_SOURCE_DIR}/exports.map")
