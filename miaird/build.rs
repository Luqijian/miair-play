fn main() {
    // vendored 标准 KCP（skywind3000/kcp），保证与手机侧 KCP 线格式零偏差；
    // Python kcp==0.1.6 即绑定同一实现。
    cc::Build::new()
        .file("vendor/kcp/ikcp.c")
        .include("vendor/kcp")
        .warnings(false)
        .compile("kcp_c");
    println!("cargo:rerun-if-changed=vendor/kcp/ikcp.c");
    println!("cargo:rerun-if-changed=vendor/kcp/ikcp.h");
}
