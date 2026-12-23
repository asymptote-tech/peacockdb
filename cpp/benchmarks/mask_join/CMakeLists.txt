cmake_minimum_required(VERSION 3.30.4 FATAL_ERROR)

# H100 by default. The cuDF prefix ships cudart 12.2 while nvcc is 12.9, so the runtime is
# the shared one: a static 12.9 copy beside libcudf's 12.2 is what scripts/env/no-static-cudart.sh
# guards the engine against.
if(NOT DEFINED CMAKE_CUDA_ARCHITECTURES)
  set(CMAKE_CUDA_ARCHITECTURES 90)
endif()
set(CMAKE_CUDA_RUNTIME_LIBRARY Shared)
if(NOT DEFINED CMAKE_CUDA_HOST_COMPILER AND DEFINED ENV{CXX})
  set(CMAKE_CUDA_HOST_COMPILER "$ENV{CXX}" CACHE FILEPATH "")
endif()

project(mask_bench LANGUAGES CXX CUDA)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CUDA_STANDARD 20)
set(CMAKE_CUDA_STANDARD_REQUIRED ON)

add_library(mask_bench_host STATIC src/options.cpp src/report.cpp)
target_include_directories(mask_bench_host PUBLIC src)
target_compile_options(mask_bench_host PRIVATE -Wall -Wextra)

add_executable(mask_bench_host_tests tests/host_tests.cpp)
target_link_libraries(mask_bench_host_tests PRIVATE mask_bench_host)

find_package(cudf REQUIRED CONFIG)
add_executable(mask_bench src/main.cpp src/variants.cpp src/data.cu)
target_link_libraries(mask_bench PRIVATE mask_bench_host cudf::cudf)
target_compile_options(mask_bench PRIVATE
  $<$<COMPILE_LANGUAGE:CXX>:-Wall -Wextra>
  $<$<COMPILE_LANGUAGE:CUDA>:--expt-extended-lambda --expt-relaxed-constexpr>)
