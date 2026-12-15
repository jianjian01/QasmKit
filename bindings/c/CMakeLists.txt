cmake_minimum_required(VERSION 3.16)
project(QasmKitC VERSION 0.1.0 LANGUAGES C CXX)

include(GNUInstallDirs)
include(CMakePackageConfigHelpers)

option(QASMKIT_BUILD_TESTS "Build QasmKit C11 and C++17 binding tests" ON)
option(QASMKIT_USE_RELEASE "Link against Cargo release artifacts instead of debug" OFF)

set(QASMKIT_WORKSPACE_ROOT "${CMAKE_CURRENT_SOURCE_DIR}/../..")
if(NOT DEFINED QASMKIT_CARGO_PROFILE_DIR OR QASMKIT_CARGO_PROFILE_DIR STREQUAL "")
    if(QASMKIT_USE_RELEASE)
        set(QASMKIT_CARGO_PROFILE_DIR "${QASMKIT_WORKSPACE_ROOT}/target/release")
    else()
        set(QASMKIT_CARGO_PROFILE_DIR "${QASMKIT_WORKSPACE_ROOT}/target/debug")
    endif()
endif()

set(QASMKIT_INCLUDE_DIR "${CMAKE_CURRENT_SOURCE_DIR}/include")

if(WIN32)
    set(QASMKIT_SHARED_LIB "${QASMKIT_CARGO_PROFILE_DIR}/qasmkit_c.dll")
    set(QASMKIT_IMPORT_LIB "${QASMKIT_CARGO_PROFILE_DIR}/qasmkit_c.dll.lib")
    set(QASMKIT_STATIC_LIB "${QASMKIT_CARGO_PROFILE_DIR}/qasmkit_c.lib")
    set(QASMKIT_NATIVE_STATIC_LIBS ws2_32 userenv ntdll bcrypt advapi32)
    set(QASMKIT_PC_PRIVATE_LIBS "-lws2_32 -luserenv -lntdll -lbcrypt -ladvapi32")
elseif(APPLE)
    set(QASMKIT_SHARED_LIB "${QASMKIT_CARGO_PROFILE_DIR}/libqasmkit_c.dylib")
    set(QASMKIT_STATIC_LIB "${QASMKIT_CARGO_PROFILE_DIR}/libqasmkit_c.a")
    set(QASMKIT_NATIVE_STATIC_LIBS m pthread dl)
    set(QASMKIT_PC_PRIVATE_LIBS "-lm -lpthread -ldl")
else()
    set(QASMKIT_SHARED_LIB "${QASMKIT_CARGO_PROFILE_DIR}/libqasmkit_c.so")
    set(QASMKIT_STATIC_LIB "${QASMKIT_CARGO_PROFILE_DIR}/libqasmkit_c.a")
    set(QASMKIT_NATIVE_STATIC_LIBS m pthread dl)
    set(QASMKIT_PC_PRIVATE_LIBS "-lm -lpthread -ldl")
endif()

# Shared library imported target: QasmKit::qasmkit
add_library(QasmKit::qasmkit SHARED IMPORTED GLOBAL)
set_target_properties(QasmKit::qasmkit PROPERTIES
    IMPORTED_LOCATION "${QASMKIT_SHARED_LIB}"
    INTERFACE_INCLUDE_DIRECTORIES "${QASMKIT_INCLUDE_DIR}"
)
if(WIN32)
    set_target_properties(QasmKit::qasmkit PROPERTIES
        IMPORTED_IMPLIB "${QASMKIT_IMPORT_LIB}"
    )
endif()

# Static library imported target: QasmKit::qasmkit_static
add_library(QasmKit::qasmkit_static STATIC IMPORTED GLOBAL)
set_target_properties(QasmKit::qasmkit_static PROPERTIES
    IMPORTED_LOCATION "${QASMKIT_STATIC_LIB}"
    INTERFACE_INCLUDE_DIRECTORIES "${QASMKIT_INCLUDE_DIR}"
    INTERFACE_COMPILE_DEFINITIONS "QASMKIT_STATIC"
    INTERFACE_LINK_LIBRARIES "${QASMKIT_NATIVE_STATIC_LIBS}"
)

# Configure package config and pkg-config files into the build directory
configure_package_config_file(
    "${CMAKE_CURRENT_SOURCE_DIR}/cmake/QasmKitConfig.cmake.in"
    "${CMAKE_CURRENT_BINARY_DIR}/QasmKitConfig.cmake"
    INSTALL_DESTINATION "${CMAKE_INSTALL_LIBDIR}/cmake/QasmKit"
    PATH_VARS CMAKE_INSTALL_INCLUDEDIR CMAKE_INSTALL_LIBDIR CMAKE_INSTALL_BINDIR
)
write_basic_package_version_file(
    "${CMAKE_CURRENT_BINARY_DIR}/QasmKitConfigVersion.cmake"
    VERSION "${PROJECT_VERSION}"
    COMPATIBILITY SameMajorVersion
)
configure_file(
    "${CMAKE_CURRENT_SOURCE_DIR}/cmake/qasmkit.pc.in"
    "${CMAKE_CURRENT_BINARY_DIR}/qasmkit.pc"
    @ONLY
)

# Install rules
install(FILES
    "${QASMKIT_INCLUDE_DIR}/qasmkit.h"
    "${QASMKIT_INCLUDE_DIR}/qasmkit.hpp"
    DESTINATION "${CMAKE_INSTALL_INCLUDEDIR}"
)
if(EXISTS "${QASMKIT_SHARED_LIB}")
    if(WIN32)
        install(FILES "${QASMKIT_SHARED_LIB}" DESTINATION "${CMAKE_INSTALL_BINDIR}")
        install(FILES "${QASMKIT_IMPORT_LIB}" DESTINATION "${CMAKE_INSTALL_LIBDIR}")
    else()
        install(FILES "${QASMKIT_SHARED_LIB}" DESTINATION "${CMAKE_INSTALL_LIBDIR}")
    endif()
endif()
if(EXISTS "${QASMKIT_STATIC_LIB}")
    install(FILES "${QASMKIT_STATIC_LIB}" DESTINATION "${CMAKE_INSTALL_LIBDIR}")
endif()
install(FILES
    "${CMAKE_CURRENT_BINARY_DIR}/QasmKitConfig.cmake"
    "${CMAKE_CURRENT_BINARY_DIR}/QasmKitConfigVersion.cmake"
    DESTINATION "${CMAKE_INSTALL_LIBDIR}/cmake/QasmKit"
)
install(FILES
    "${CMAKE_CURRENT_BINARY_DIR}/qasmkit.pc"
    DESTINATION "${CMAKE_INSTALL_LIBDIR}/pkgconfig"
)

if(QASMKIT_BUILD_TESTS)
    enable_testing()

    add_executable(qasmkit_c_api_test_shared "${CMAKE_CURRENT_SOURCE_DIR}/tests/c_api_test.c")
    set_target_properties(qasmkit_c_api_test_shared PROPERTIES C_STANDARD 11 C_STANDARD_REQUIRED ON)
    target_link_libraries(qasmkit_c_api_test_shared PRIVATE QasmKit::qasmkit)
    if(WIN32)
        add_custom_command(TARGET qasmkit_c_api_test_shared POST_BUILD
            COMMAND ${CMAKE_COMMAND} -E copy_if_different
                "${QASMKIT_SHARED_LIB}"
                "$<TARGET_FILE_DIR:qasmkit_c_api_test_shared>"
        )
    elseif(UNIX)
        set_target_properties(qasmkit_c_api_test_shared PROPERTIES
            BUILD_RPATH "${QASMKIT_CARGO_PROFILE_DIR}"
        )
    endif()
    add_test(NAME c_api_test_shared COMMAND qasmkit_c_api_test_shared)

    add_executable(qasmkit_c_api_test_static "${CMAKE_CURRENT_SOURCE_DIR}/tests/c_api_test.c")
    set_target_properties(qasmkit_c_api_test_static PROPERTIES C_STANDARD 11 C_STANDARD_REQUIRED ON)
    target_link_libraries(qasmkit_c_api_test_static PRIVATE QasmKit::qasmkit_static)
    add_test(NAME c_api_test_static COMMAND qasmkit_c_api_test_static)

    add_executable(qasmkit_cpp_api_test_shared "${CMAKE_CURRENT_SOURCE_DIR}/tests/cpp_api_test.cpp")
    set_target_properties(qasmkit_cpp_api_test_shared PROPERTIES CXX_STANDARD 17 CXX_STANDARD_REQUIRED ON)
    target_link_libraries(qasmkit_cpp_api_test_shared PRIVATE QasmKit::qasmkit)
    if(WIN32)
        add_custom_command(TARGET qasmkit_cpp_api_test_shared POST_BUILD
            COMMAND ${CMAKE_COMMAND} -E copy_if_different
                "${QASMKIT_SHARED_LIB}"
                "$<TARGET_FILE_DIR:qasmkit_cpp_api_test_shared>"
        )
    elseif(UNIX)
        set_target_properties(qasmkit_cpp_api_test_shared PROPERTIES
            BUILD_RPATH "${QASMKIT_CARGO_PROFILE_DIR}"
        )
    endif()
    add_test(NAME cpp_api_test_shared COMMAND qasmkit_cpp_api_test_shared)

    add_executable(qasmkit_cpp_api_test_static "${CMAKE_CURRENT_SOURCE_DIR}/tests/cpp_api_test.cpp")
    set_target_properties(qasmkit_cpp_api_test_static PROPERTIES CXX_STANDARD 17 CXX_STANDARD_REQUIRED ON)
    target_link_libraries(qasmkit_cpp_api_test_static PRIVATE QasmKit::qasmkit_static)
    add_test(NAME cpp_api_test_static COMMAND qasmkit_cpp_api_test_static)
endif()
