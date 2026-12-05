if(NOT (CMAKE_CURRENT_SOURCE_DIR STREQUAL CMAKE_SOURCE_DIR AND PROJECT_NAME STREQUAL "llama.cpp"))
  return()
endif()

set(LLAMA_OPENSSL OFF CACHE BOOL "Euclid uses local model files" FORCE)

# The native dependency's vendored HTTP library needs a Windows SDK declaration for CreateFile2.
if(MINGW)
  function(euclid_configure_mingw_targets)
    if(TARGET cpp-httplib)
      target_compile_definitions(cpp-httplib PUBLIC _WIN32_WINNT=0x0A00)
    endif()

    # llama-cpp-sys-2 discovers MinGW archives by their lib*.a names.
    set_target_properties(ggml ggml-base ggml-cpu PROPERTIES PREFIX "lib")
  endfunction()

  cmake_language(DEFER CALL euclid_configure_mingw_targets)
endif()
