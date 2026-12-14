cmake_minimum_required(VERSION 3.20)
project(imp_tcp LANGUAGES C)
include(GNUInstallDirs)
find_program(CARGO_EXECUTABLE cargo REQUIRED)
find_package(Threads REQUIRED)

# The C consumer has no Tokio dependency. Let Cargo track its source inputs.
set(_target "${CMAKE_CURRENT_BINARY_DIR}/cargo")
set(_archive "${_target}/release/libimptcp.a")
set(_shared "${_target}/release/libimptcp${CMAKE_SHARED_LIBRARY_SUFFIX}")
add_custom_target(imp_tcp_cargo ALL
  COMMAND "${CARGO_EXECUTABLE}" build --locked --release --no-default-features
          --manifest-path "${CMAKE_CURRENT_SOURCE_DIR}/Cargo.toml"
          --target-dir "${_target}"
  BYPRODUCTS "${_archive}" "${_shared}"
  VERBATIM)
add_library(ImpTcp::static STATIC IMPORTED GLOBAL)
add_library(ImpTcp::shared SHARED IMPORTED GLOBAL)
set_target_properties(ImpTcp::static PROPERTIES
  IMPORTED_LOCATION "${_archive}"
  INTERFACE_LINK_LIBRARIES "Threads::Threads;${CMAKE_DL_LIBS};m")
set_target_properties(ImpTcp::shared PROPERTIES IMPORTED_LOCATION "${_shared}")
foreach(_lib IN ITEMS ImpTcp::static ImpTcp::shared)
  add_dependencies(${_lib} imp_tcp_cargo)
  set_target_properties(${_lib} PROPERTIES
    INTERFACE_INCLUDE_DIRECTORIES "${CMAKE_CURRENT_SOURCE_DIR}/include")
endforeach()
install(FILES "${_archive}" "${_shared}" DESTINATION "${CMAKE_INSTALL_LIBDIR}")
install(FILES include/imp_tcp.h DESTINATION "${CMAKE_INSTALL_INCLUDEDIR}")
