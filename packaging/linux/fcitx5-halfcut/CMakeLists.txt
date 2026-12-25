cmake_minimum_required(VERSION 3.16)
project(fcitx5-halfcut LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

include(GNUInstallDirs)

find_package(Fcitx5Core REQUIRED)

if(DEFINED FCITX_INSTALL_ADDONDIR)
    set(HALFCUT_ADDON_LIBDIR "${FCITX_INSTALL_ADDONDIR}")
else()
    set(HALFCUT_ADDON_LIBDIR "${CMAKE_INSTALL_LIBDIR}/fcitx5")
endif()

if(DEFINED FCITX_INSTALL_PKGDATADIR)
    set(HALFCUT_DATADIR "${FCITX_INSTALL_PKGDATADIR}")
else()
    set(HALFCUT_DATADIR "${CMAKE_INSTALL_DATADIR}/fcitx5")
endif()

set(HALFCUT_LINUX_IME_BIN "halfcut-linux-ime" CACHE STRING "Path to halfcut-linux-ime bridge binary")
set(HALFCUT_VERSION "0.1.20" CACHE STRING "Halfcut Fcitx5 addon version")

add_library(halfcut_bridge MODULE
    src/halfcut.cpp
    src/halfcut.h
)

set_target_properties(halfcut_bridge PROPERTIES
    PREFIX "lib"
    OUTPUT_NAME "halfcut_bridge"
    CXX_VISIBILITY_PRESET hidden
    VISIBILITY_INLINES_HIDDEN ON
)

target_link_libraries(halfcut_bridge
    PRIVATE
        Fcitx5::Core
)

target_compile_definitions(halfcut_bridge
    PRIVATE
        HALFCUT_LINUX_IME_BIN="${HALFCUT_LINUX_IME_BIN}"
        HALFCUT_ADDON_VERSION="${HALFCUT_VERSION}"
)

target_compile_options(halfcut_bridge
    PRIVATE
        -Wall
        -Wextra
        -Wpedantic
)

configure_file(
    src/halfcut-addon.conf.in
    "${CMAKE_CURRENT_BINARY_DIR}/halfcut-addon.conf"
    @ONLY
)

configure_file(
    src/halfcut.conf.in
    "${CMAKE_CURRENT_BINARY_DIR}/halfcut.conf"
    @ONLY
)

install(TARGETS halfcut_bridge
    LIBRARY DESTINATION "${HALFCUT_ADDON_LIBDIR}"
)

install(FILES "${CMAKE_CURRENT_BINARY_DIR}/halfcut-addon.conf"
    DESTINATION "${HALFCUT_DATADIR}/addon"
    RENAME "halfcut.conf"
)

install(FILES "${CMAKE_CURRENT_BINARY_DIR}/halfcut.conf"
    DESTINATION "${HALFCUT_DATADIR}/inputmethod"
    RENAME "halfcut.conf"
)
