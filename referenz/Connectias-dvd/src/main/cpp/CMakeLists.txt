cmake_minimum_required(VERSION 3.22)
project(dvdbridge C)

set(THIRD_PARTY_DIR ${CMAKE_CURRENT_SOURCE_DIR}/third_party/${ANDROID_ABI})

add_library(dvdbridge SHARED dvd_bridge.c)
target_include_directories(dvdbridge PRIVATE ${THIRD_PARTY_DIR}/include)

add_library(dvdnav_static STATIC IMPORTED)
set_target_properties(dvdnav_static PROPERTIES IMPORTED_LOCATION ${THIRD_PARTY_DIR}/lib/libdvdnav.a)

add_library(dvdread_static STATIC IMPORTED)
set_target_properties(dvdread_static PROPERTIES IMPORTED_LOCATION ${THIRD_PARTY_DIR}/lib/libdvdread.a)

add_library(dvdcss_static STATIC IMPORTED)
set_target_properties(dvdcss_static PROPERTIES IMPORTED_LOCATION ${THIRD_PARTY_DIR}/lib/libdvdcss.a)

find_library(log-lib log)

# Layered, non-circular dependency chain: dvdnav -> dvdread -> dvdcss.
target_link_libraries(dvdbridge
    dvdnav_static
    dvdread_static
    dvdcss_static
    ${log-lib}
)
