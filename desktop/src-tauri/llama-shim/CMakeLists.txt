# Сборка solflow_llama для Windows (MSVC): llama.cpp статикой + шим одной
# DLL, импортная библиотека появляется сама. На macOS то же делает
# build-macos.sh (там нужен force_load и вшитый Metal-шейдер).
#
#   cmake -S llama-shim -B shim-build -DLLAMA_DIR=путь/к/llama.cpp
#   cmake --build shim-build --config Release
cmake_minimum_required(VERSION 3.20)
project(solflow_llama C CXX)

set(LLAMA_DIR "" CACHE PATH "Клон llama.cpp")
if(NOT LLAMA_DIR)
    message(FATAL_ERROR "нужен -DLLAMA_DIR=путь/к/llama.cpp")
endif()

# Видеокарта через Vulkan: работает на NVIDIA и AMD, CUDA не нужна.
# Без видеокарты или без флага DLL честно считает на процессоре.
option(SF_VULKAN "Собрать с Vulkan-бэкендом" OFF)
if(SF_VULKAN)
    set(GGML_VULKAN ON CACHE BOOL "" FORCE)
endif()

# This DLL is redistributed. A native MSVC build can put AVX-512 in
# ggml_backend_cpu_reg_get_device even on the first Vulkan-enabled load.
# Pin x64 codegen regardless of the build host and stale CMake cache entries.
if(WIN32 AND (CMAKE_GENERATOR_PLATFORM STREQUAL "x64" OR CMAKE_SYSTEM_PROCESSOR MATCHES "^(AMD64|amd64|x86_64)$"))
    set(GGML_NATIVE OFF CACHE BOOL "" FORCE)
    set(GGML_CPU_ALL_VARIANTS OFF CACHE BOOL "" FORCE)
    set(GGML_AVX2 ON CACHE BOOL "" FORCE)
    foreach(feature AVX512 AVX512_VBMI AVX512_VNNI AVX512_BF16 AVX_VNNI AMX_TILE AMX_INT8 AMX_BF16 BMI2)
        set(GGML_${feature} OFF CACHE BOOL "" FORCE)
    endforeach()
endif()

set(BUILD_SHARED_LIBS OFF CACHE BOOL "" FORCE)
set(LLAMA_BUILD_TESTS OFF CACHE BOOL "" FORCE)
set(LLAMA_BUILD_EXAMPLES OFF CACHE BOOL "" FORCE)
set(LLAMA_BUILD_TOOLS OFF CACHE BOOL "" FORCE)
set(LLAMA_BUILD_SERVER OFF CACHE BOOL "" FORCE)
set(LLAMA_BUILD_COMMON OFF CACHE BOOL "" FORCE)
set(LLAMA_CURL OFF CACHE BOOL "" FORCE)
# Статические куски пойдут в общую DLL.
set(CMAKE_POSITION_INDEPENDENT_CODE ON)

add_subdirectory(${LLAMA_DIR} llama-build)

add_library(solflow_llama SHARED sf_llama.c)
target_include_directories(solflow_llama PRIVATE
    ${LLAMA_DIR}/include
    ${LLAMA_DIR}/ggml/include)
target_link_libraries(solflow_llama PRIVATE llama)
if(SF_VULKAN)
    # Явная ссылка: иначе MSVC выбрасывает «неиспользуемый» статический
    # бэкенд, и DLL молча считает на процессоре.
    target_compile_definitions(solflow_llama PRIVATE SF_WITH_VULKAN)
    target_link_libraries(solflow_llama PRIVATE ggml-vulkan)
endif()
