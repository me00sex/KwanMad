fn main() {
    cc::Build::new()
        .file("src/ko_runtime_c.c")
        .compile("ko_runtime_c");
}
