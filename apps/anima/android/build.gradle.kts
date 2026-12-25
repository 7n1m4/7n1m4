// SPDX-License-Identifier: MIT

import org.gradle.util.GradleVersion

require(GradleVersion.current() == GradleVersion.version("8.14")) {
    "The native Android preview requires Gradle 8.14 and Java 17."
}

val previewBuild = layout.projectDirectory.dir("../../../target/android-preview")
layout.buildDirectory.set(previewBuild.dir("gradle"))

subprojects {
    layout.buildDirectory.set(previewBuild.dir("gradle/$name"))
}

tasks.register<Delete>("clean") {
    delete(previewBuild)
}
