fn main() {
    for f in speakrs::models::required_model_files(speakrs::ExecutionMode::CoreMl) {
        println!("{f}");
    }
}
