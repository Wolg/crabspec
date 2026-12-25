<?php

declare(strict_types=1);

use App\Articles\Controllers\Articles\DeleteArticleController;
use App\Articles\Controllers\Articles\GetArticleController;
use App\Articles\Controllers\Articles\ListArticlesController;
use App\Articles\Controllers\Articles\ListArticlesFeedController;
use App\Articles\Controllers\Articles\StoreArticleController;
use App\Articles\Controllers\Tags\ListTagsController;
use App\Articles\Controllers\Articles\UpdateArticleController;
use App\Articles\Controllers\Comments\DeleteCommentController;
use App\Articles\Controllers\Comments\ListCommentController;
use App\Articles\Controllers\Comments\StoreCommentController;
use App\Articles\Controllers\Favorite\FavoriteArticleController;
use App\Articles\Controllers\Favorite\UnfavoriteArticleController;
use App\Auth\Controllers\LoginController;
use App\Auth\Controllers\RegisterController;
use App\Auth\Controllers\ShowUserController;
use App\Auth\Controllers\UpdateUserController;
use App\Profile\Controllers\FollowController;
use App\Profile\Controllers\ShowUserController as ShowProfileController;
use App\Profile\Controllers\UnfollowController;
use Illuminate\Support\Facades\Route;

// Public, as the RealWorld spec has them; a valid token still makes `following` and
// `favorited` reflect the caller (the default guard is `api`).
Route::prefix('users')->name('users.')->group(function (): void {
    Route::post('/login', [LoginController::class, 'login'])->name('login');
    Route::post('/', [RegisterController::class, 'register'])->name('register');
});

Route::get('/articles', [ListArticlesController::class, 'list'])->name('list');
Route::get('/tags', [ListTagsController::class, 'list'])->name('tags');
Route::get('/profiles/{username}', [ShowProfileController::class, 'show'])->name('profile.show');

Route::middleware('auth:api')->group(function (): void {
    Route::prefix('user')->name('user.')->group(function (): void {
        Route::get('/', [ShowUserController::class, 'show'])->name('show');
        Route::put('/', [UpdateUserController::class, 'update'])->name('update');
    });

    Route::prefix('profiles')->name('profile.')->group(function (): void {
        Route::post('/{username}/follow', [FollowController::class, 'follow'])->name('follow');
        Route::delete('/{username}/follow', [UnfollowController::class, 'unfollow'])->name('unfollow');
    });

    Route::get('/articles/feed', [ListArticlesFeedController::class, 'list'])->name('articles.feed');
    Route::post('/articles', [StoreArticleController::class, 'store'])->name('articles.store');
    Route::prefix('articles')->name('articles.')->group(function (): void {
        Route::put('/{article:slug}', [UpdateArticleController::class, 'update'])->name('update');
        Route::delete('/{article:slug}', [DeleteArticleController::class, 'remove'])->name('delete');
        Route::post('/{article:slug}/comments', [StoreCommentController::class, 'store'])->name('comments.store');
        Route::delete('/{article:slug}/comments/{comment}', [DeleteCommentController::class, 'remove'])->name('comments.remove');
        Route::post('/{article:slug}/favorite', [FavoriteArticleController::class, 'favorite'])->name('favorite');
        Route::delete('/{article:slug}/favorite', [UnfavoriteArticleController::class, 'unfavorite'])->name('unfavorite');
    });
});

// After `/articles/feed`, so `feed` isn't taken for a slug.
Route::get('/articles/{article:slug}', [GetArticleController::class, 'show'])->name('articles.show');
Route::get('/articles/{article:slug}/comments', [ListCommentController::class, 'list'])->name('articles.comments.index');
