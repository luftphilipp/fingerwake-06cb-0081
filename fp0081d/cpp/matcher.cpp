// The OpenCV part of the matcher, with a plain C interface so that Rust can call it.
//
// SIFT points, ratio test, then a RANSAC search for one rotation and shift that explains the
// matches. The score is the number of points that agree, where each point counts once. The limit
// for accepting a finger was tuned on these scores: do not change the settings.
//
// No C++ exception may reach Rust, so every function catches them and reports an error instead.

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <memory>
#include <set>
#include <utility>
#include <vector>

#include <opencv2/calib3d.hpp>
#include <opencv2/features2d.hpp>

struct Features {
    std::vector<cv::Point2f> points;
    cv::Mat descriptors;
};

namespace {

constexpr float kRatio = 0.85f;
constexpr double kRansacPixels = 6.0;

int score(const Features &probe, const Features &enrolled) {
    if (probe.descriptors.rows < 3 || enrolled.descriptors.rows < 3)
        return 0;

    // For each point of the probe, find the two most similar enrolled points. Keep it only if
    // the best is clearly better than the second.
    std::vector<std::vector<cv::DMatch>> pairs;
    cv::BFMatcher(cv::NORM_L2).knnMatch(probe.descriptors, enrolled.descriptors, pairs, 2);
    std::vector<cv::Point2f> from, to;
    for (const auto &p : pairs) {
        // As in Python, where these numbers are 64-bit.
        if (p.size() == 2 && double(p[0].distance) < double(kRatio) * double(p[1].distance)) {
            from.push_back(probe.points[p[0].queryIdx]);
            to.push_back(enrolled.points[p[0].trainIdx]);
        }
    }
    if (from.size() < 4)
        return 0;

    std::vector<uchar> agrees;
    const cv::Mat move =
        cv::estimateAffinePartial2D(from, to, agrees, cv::RANSAC, kRansacPixels, 2000, 0.995);
    if (move.empty())
        return 0;
    // Both pictures come from the same sensor, so the size must stay about the same.
    const double size = std::hypot(move.at<double>(0, 0), move.at<double>(1, 0));
    if (!(size > 0.85 && size < 1.15))
        return 0;
    // SIFT can report one place several times, and several points can match the same one. Count
    // each place once, on both sides: otherwise a few places could give a high score.
    std::set<std::pair<float, float>> places_from, places_to;
    for (size_t i = 0; i < agrees.size(); i++) {
        if (agrees[i]) {
            places_from.emplace(from[i].x, from[i].y);
            places_to.emplace(to[i].x, to[i].y);
        }
    }
    return static_cast<int>(std::min(places_from.size(), places_to.size()));
}

} // namespace

extern "C" {

// Returns null on error. The caller must free the result with fp_features_free.
Features *fp_features_new(const uint8_t *pixels, int width, int height) noexcept {
    try {
        // OpenCV only reads the picture; it just has no const version of this constructor.
        const cv::Mat picture(height, width, CV_8UC1, const_cast<uint8_t *>(pixels));
        auto features = std::make_unique<Features>();
        std::vector<cv::KeyPoint> found;
        cv::SIFT::create(0, 3, 0.02, 12)
            ->detectAndCompute(picture, cv::noArray(), found, features->descriptors);
        for (const auto &k : found)
            features->points.push_back(k.pt);
        return features.release();
    } catch (...) {
        return nullptr;
    }
}

int fp_features_count(const Features *features) noexcept {
    return static_cast<int>(features->points.size());
}

// Copies `count` points: x and y of each into `places`, and 128 numbers of each into `looks`.
// SIFT's numbers are whole and from 0 to 255, so a byte holds them exactly.
int fp_features_copy(const Features *features, int count, float *places, uint8_t *looks) noexcept {
    const cv::Mat &from = features->descriptors;
    if (count != static_cast<int>(features->points.size()) || count != from.rows)
        return -1;
    if (count > 0 && (from.cols != 128 || from.type() != CV_32F))
        return -1;
    for (int i = 0; i < count; i++) {
        places[2 * i] = features->points[i].x;
        places[2 * i + 1] = features->points[i].y;
        for (int k = 0; k < 128; k++) {
            const float value = from.at<float>(i, k);
            const auto byte = static_cast<uint8_t>(value >= 0 && value <= 255 ? value : 0);
            if (static_cast<float>(byte) != value)
                return -1;
            looks[128 * i + k] = byte;
        }
    }
    return 0;
}

// The reverse of fp_features_copy. Returns null on error.
Features *fp_features_restore(int count, const float *places, const uint8_t *looks) noexcept {
    try {
        auto features = std::make_unique<Features>();
        for (int i = 0; i < count; i++)
            features->points.emplace_back(places[2 * i], places[2 * i + 1]);
        features->descriptors.create(count, 128, CV_32F);
        for (int i = 0; i < count; i++)
            for (int k = 0; k < 128; k++)
                features->descriptors.at<float>(i, k) = looks[128 * i + k];
        return features.release();
    } catch (...) {
        return nullptr;
    }
}

void fp_features_free(Features *features) noexcept { delete features; }

// Returns the score, or -1 on error.
int fp_features_score(const Features *probe, const Features *enrolled) noexcept {
    try {
        return score(*probe, *enrolled);
    } catch (...) {
        return -1;
    }
}

} // extern "C"
