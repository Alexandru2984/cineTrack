const { withProjectBuildGradle } = require('expo/config-plugins');

/**
 * Pin the one library the Android build asks for by a range of versions.
 *
 * expo-updates needs bcutil 1.81, whose POM asks for bcprov `[1.81,1.82)`. A
 * range means listing the versions on Maven Central in every build, even with
 * every file already in the Gradle cache, so one failed request to Central
 * fails the build. It did twice on 2026-12-22. 1.81 is the only version in the
 * range, so the pin changes how it is found and not what is built.
 *
 * Only that exact range is replaced: when expo-updates moves to another bcutil,
 * this does nothing, and its test fails so that it gets removed.
 */
const RANGE = '[1.81,1.82)';
const VERSION = '1.81';

const RULE = `
// Added by plugins/with-pinned-bouncycastle.js
allprojects {
  configurations.configureEach {
    resolutionStrategy.eachDependency { details ->
      if (details.requested.group == 'org.bouncycastle' && details.requested.version == '${RANGE}') {
        details.useVersion('${VERSION}')
        details.because('a range would be looked up on Maven Central in every build')
      }
    }
  }
}
`;

function pinBouncyCastle(contents) {
  return contents.includes(RULE) ? contents : contents + RULE;
}

module.exports = (config) =>
  withProjectBuildGradle(config, (gradle) => {
    if (gradle.modResults.language !== 'groovy') {
      throw new Error('with-pinned-bouncycastle writes Groovy, and android/build.gradle is not Groovy');
    }
    gradle.modResults.contents = pinBouncyCastle(gradle.modResults.contents);
    return gradle;
  });
module.exports.pinBouncyCastle = pinBouncyCastle;
