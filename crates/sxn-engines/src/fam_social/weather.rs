//! The weather: wttr.in, open-meteo and duckduckgo weather.  Each answers
//! with one weather answer (upstream `WeatherAnswer`): the current weather
//! and the forecasts.

use serde_json::Value;
use sxn_core::engine::{EngineResponse, EngineResult, SearchContext};
use sxn_core::model::{Answer, AnswerKind, GeoLocation, Measure, Weather, WeatherItem};

use super::{
    array, iso_date, json, number, quote, text, timestamp, urlencode, Request, SocialEngine,
};
use crate::general::duckduckgo_region;

/// One reading of a weather service (the units are the ones of upstream).
struct Reading {
    temperature: f64,
    feels_like: f64,
    condition: &'static str,
    wind_from: f64,
    wind_speed: f64,
    wind_unit: &'static str,
    pressure: f64,
    humidity: f64,
    cloud_cover: f64,
}

impl Reading {
    /// The item of the answer; the current weather (no `datetime`) has a summary.
    fn item(self, location: &GeoLocation, datetime: Option<String>) -> WeatherItem {
        let measure = |val: f64, unit: &str| {
            Some(Measure {
                val,
                unit: unit.into(),
            })
        };
        let summary = match datetime {
            Some(_) => String::new(),
            None => format!(
                "{}: {} °C, {}",
                location.name, self.temperature, self.condition
            ),
        };
        WeatherItem {
            location: location.clone(),
            temperature: Measure {
                val: self.temperature,
                unit: "°C".into(),
            },
            condition: self.condition.into(),
            datetime,
            summary,
            feels_like: measure(self.feels_like, "°C"),
            pressure: measure(self.pressure, "hPa"),
            humidity: measure(self.humidity, "%"),
            wind_from: measure(self.wind_from, "°"),
            wind_speed: measure(self.wind_speed, self.wind_unit),
            cloud_cover: Some(self.cloud_cover.round() as i64),
        }
    }
}

/// The answer of a weather service.
fn answer(current: WeatherItem, forecasts: Vec<WeatherItem>, service: &str) -> EngineResponse {
    let weather = Weather {
        current,
        forecasts,
        service: service.into(),
    };
    EngineResponse {
        answers: vec![Answer {
            kind: AnswerKind::Weather(Box::new(weather)),
            ..Default::default()
        }],
        ..Default::default()
    }
}

/// The condition of a code of a table (upstream fails on an unknown code).
fn condition(table: &[(&str, &'static str)], code: &str) -> &'static str {
    let mut table = table.iter();
    table.find(|(known, _)| *known == code).map_or("", |c| c.1)
}

// wttr.in

/// World Weather Online's codes (upstream `WWO_TO_CONDITION`).
const WWO: &[(&str, &str)] = &[
    ("113", "clear sky"),
    ("116", "partly cloudy"),
    ("119", "cloudy"),
    ("122", "fair"),
    ("143", "fair"),
    ("176", "light rain showers"),
    ("179", "light snow showers"),
    ("182", "light sleet showers"),
    ("185", "light sleet"),
    ("200", "rain and thunder"),
    ("227", "light snow"),
    ("230", "heavy snow"),
    ("248", "fog"),
    ("260", "fog"),
    ("263", "light rain showers"),
    ("266", "light rain showers"),
    ("281", "light sleet showers"),
    ("284", "light snow showers"),
    ("293", "light rain showers"),
    ("296", "light rain"),
    ("299", "rain showers"),
    ("302", "rain"),
    ("305", "heavy rain showers"),
    ("308", "heavy rain"),
    ("311", "light sleet"),
    ("314", "sleet"),
    ("317", "light sleet"),
    ("320", "heavy sleet"),
    ("323", "light snow showers"),
    ("326", "light snow showers"),
    ("329", "heavy snow showers"),
    ("332", "heavy snow"),
    ("335", "heavy snow showers"),
    ("338", "heavy snow"),
    ("350", "light sleet"),
    ("353", "light rain showers"),
    ("356", "heavy rain showers"),
    ("359", "heavy rain"),
    ("362", "light sleet showers"),
    ("365", "sleet showers"),
    ("368", "light snow showers"),
    ("371", "heavy snow showers"),
    ("374", "light sleet showers"),
    ("377", "heavy sleet"),
    ("386", "rain showers and thunder"),
    ("389", "heavy rain showers and thunder"),
    ("392", "snow showers and thunder"),
    ("395", "heavy snow showers"),
];

pub(super) fn wttr_request(ctx: &SearchContext) -> Request {
    // the language of the descriptions (miyami maps the codes itself)
    let language = match ctx.searxng_locale() {
        "all" => "en",
        locale => locale.split(['-', '_']).next().unwrap_or("en"),
    };
    let query = quote(&ctx.query);
    Request::get(format!("https://wttr.in/{query}?format=j1&lang={language}"))
}

pub(super) fn wttr(body: &str) -> EngineResult<EngineResponse> {
    // HTTP 404: an unknown place
    if body.is_empty() {
        return Ok(EngineResponse::default());
    }
    let data = json(body)?;
    let Some(current) = data.pointer("/current_condition/0") else {
        return Ok(EngineResponse::default());
    };
    // the place wttr.in found (upstream asks open-meteo's geocoding again)
    let area = data.pointer("/nearest_area/0").unwrap_or(&Value::Null);
    let location = GeoLocation {
        name: text(area, "/areaName/0/value"),
        latitude: number(area, "/latitude").unwrap_or_default(),
        longitude: number(area, "/longitude").unwrap_or_default(),
        ..Default::default()
    };
    let reading = |item: &Value| {
        let value = |key: &str| number(item, key).unwrap_or_default();
        Reading {
            temperature: number(item, "/temp_C").unwrap_or_else(|| value("/tempC")),
            feels_like: value("/FeelsLikeC"),
            condition: condition(WWO, &text(item, "/weatherCode")),
            wind_from: value("/winddirDegree"),
            wind_speed: value("/windspeedKmph"),
            wind_unit: "km/h",
            pressure: value("/pressure"),
            humidity: value("/humidity"),
            cloud_cover: value("/cloudcover"),
        }
    };
    let mut forecasts = Vec::new();
    for day in array(&data, "/weather") {
        let date = text(day, "/date");
        let hourly = array(day, "/hourly");
        let slot = 24 / hourly.len().max(1);
        for (index, hour) in hourly.iter().enumerate() {
            // `time` is `300` for 03:00 (upstream: the slot's hour + 1)
            let time = number(hour, "/time").map(|time| time as usize / 100);
            let datetime = format!("{date}T{:02}:00:00", time.unwrap_or(index * slot));
            forecasts.push(reading(hour).item(&location, Some(datetime)));
        }
    }
    let current = reading(current).item(&location, None);
    Ok(answer(current, forecasts, "wttr.in"))
}

// open-meteo

/// What open-meteo is asked for (upstream `data_of_interest`).
const OPEN_METEO_DATA: &[&str] = &[
    "temperature_2m",
    "apparent_temperature",
    "relative_humidity_2m",
    "cloud_cover",
    "pressure_msl",
    "wind_speed_10m",
    "wind_direction_10m",
    "weather_code",
];

/// The WMO codes (upstream `WMO_TO_CONDITION`).
const WMO: &[(&str, &str)] = &[
    ("0", "clear sky"),
    ("1", "fair"),
    ("2", "partly cloudy"),
    ("3", "cloudy"),
    ("45", "fog"),
    ("48", "fog"),
    ("51", "light rain"),
    ("53", "light rain"),
    ("55", "light rain"),
    ("56", "light sleet showers"),
    ("57", "light sleet"),
    ("61", "light rain"),
    ("63", "rain"),
    ("65", "heavy rain"),
    ("66", "light sleet showers"),
    ("67", "light sleet"),
    ("71", "light sleet"),
    ("73", "sleet"),
    ("75", "heavy sleet"),
    ("77", "snow"),
    ("80", "light rain showers"),
    ("81", "rain showers"),
    ("82", "heavy rain showers"),
    ("85", "snow showers"),
    ("86", "heavy snow showers"),
    ("95", "rain and thunder"),
    ("96", "light snow and thunder"),
    ("99", "heavy snow and thunder"),
];

/// The place of a query (upstream `GeoLocation.by_query`): the first place
/// of open-meteo's geocoding as a JSON object, empty when there is none.
pub(super) async fn geocode(ctx: &SearchContext) -> EngineResult<String> {
    let query = urlencode(&[("name", ctx.query.clone())]);
    let url = format!("https://geocoding-api.open-meteo.com/v1/search?{query}");
    Ok(place_of(&ctx.http.get_text(&url).await?))
}

/// The first place of an answer of open-meteo's geocoding (empty: none).
pub fn place_of(geocoding: &str) -> String {
    let data: Value = serde_json::from_str(geocoding).unwrap_or_default();
    let place = data.pointer("/results/0");
    place.map(Value::to_string).unwrap_or_default()
}

/// The location of the weather answer of a place of the geocoding.
fn location_of(place: &Value) -> GeoLocation {
    GeoLocation {
        name: text(place, "/name"),
        latitude: number(place, "/latitude").unwrap_or_default(),
        longitude: number(place, "/longitude").unwrap_or_default(),
        elevation: number(place, "/elevation").unwrap_or_default(),
        country_code: text(place, "/country_code"),
        timezone: text(place, "/timezone"),
    }
}

/// The forecast of a place (`None`: the query is no place, upstream does
/// not ask the engine).
pub(super) fn open_meteo_request(place: &str) -> Option<Request> {
    let place: Value = serde_json::from_str(place).ok()?;
    let location = location_of(&place);
    let data = OPEN_METEO_DATA.join(",");
    let args = [
        ("latitude", location.latitude.to_string()),
        ("longitude", location.longitude.to_string()),
        ("timeformat", "unixtime".to_string()),
        // the time zone of the place
        ("timezone", "auto".to_string()),
        ("format", "json".to_string()),
        ("current", data.clone()),
        ("forecast_days", "3".to_string()),
        ("hourly", data),
    ];
    Some(Request::get(format!(
        "https://api.open-meteo.com/v1/forecast?{}",
        urlencode(&args)
    )))
}

pub(super) fn open_meteo(body: &str, place: &str) -> EngineResult<EngineResponse> {
    let place: Value = serde_json::from_str(place).unwrap_or_default();
    let location = location_of(&place);
    let data = json(body)?;
    let reading = |value: &dyn Fn(&str) -> f64| Reading {
        temperature: value("temperature_2m"),
        feels_like: value("apparent_temperature"),
        condition: condition(WMO, &value("weather_code").to_string()),
        wind_from: value("wind_direction_10m"),
        wind_speed: value("wind_speed_10m"),
        wind_unit: "km/h",
        pressure: value("pressure_msl"),
        humidity: value("relative_humidity_2m"),
        cloud_cover: value("cloud_cover"),
    };
    let current = reading(&|key| number(&data, &format!("/current/{key}")).unwrap_or_default());
    let now = number(&data, "/current/time").unwrap_or_default();
    // the local time of the place (upstream: the time of the server)
    let offset = number(&data, "/utc_offset_seconds").unwrap_or_default() as i64;
    let mut forecasts = Vec::new();
    for (index, time) in array(&data, "/hourly/time").iter().enumerate() {
        let Some(time) = time.as_f64().filter(|time| *time >= now) else {
            continue;
        };
        let value = |key: &str| number(&data, &format!("/hourly/{key}/{index}"));
        let hour = reading(&|key| value(key).unwrap_or_default());
        forecasts.push(hour.item(&location, timestamp(time as i64 + offset)));
    }
    let current = current.item(&location, None);
    Ok(answer(current, forecasts, "Open-meteo"))
}

// duckduckgo weather

/// Apple WeatherKit's conditions (upstream `WEATHERKIT_TO_CONDITION`).
const WEATHERKIT: &[(&str, &str)] = &[
    ("BlowingDust", "fog"),
    ("Clear", "clear sky"),
    ("Cloudy", "cloudy"),
    ("Foggy", "fog"),
    ("Haze", "fog"),
    ("MostlyClear", "clear sky"),
    ("MostlyCloudy", "partly cloudy"),
    ("PartlyCloudy", "partly cloudy"),
    ("Smoky", "fog"),
    ("Breezy", "partly cloudy"),
    ("Windy", "partly cloudy"),
    ("Drizzle", "light rain"),
    ("HeavyRain", "heavy rain"),
    ("IsolatedThunderstorms", "rain and thunder"),
    ("Rain", "rain"),
    ("SunShowers", "rain"),
    ("ScatteredThunderstorms", "heavy rain and thunder"),
    ("StrongStorms", "heavy rain and thunder"),
    ("Thunderstorms", "rain and thunder"),
    ("Frigid", "clear sky"),
    ("Hail", "heavy rain"),
    ("Hot", "clear sky"),
    ("Flurries", "light snow"),
    ("Sleet", "sleet"),
    ("Snow", "light snow"),
    ("SunFlurries", "light snow"),
    ("WintryMix", "sleet"),
    ("Blizzard", "heavy snow"),
    ("BlowingSnow", "heavy snow"),
    ("FreezingDrizzle", "light sleet"),
    ("FreezingRain", "sleet"),
    ("HeavySnow", "heavy snow"),
    ("Hurricane", "rain and thunder"),
    ("TropicalStorm", "rain and thunder"),
];

pub(super) fn ddg_weather_request(engine: &SocialEngine, ctx: &SearchContext) -> Request {
    let traits = &engine.base.traits;
    let locale = ctx.searxng_locale();
    let region = duckduckgo_region(traits, locale);
    // upstream `get_ddg_lang`
    let language = traits.custom_map("lang_region").remove(locale);
    let language = language.or_else(|| traits.get_language(locale, Some("en_US")));
    let language = language.unwrap_or_else(|| "en_US".into());
    let short = language.split('_').next().unwrap_or("en");
    let url = format!(
        "https://duckduckgo.com/js/spice/forecast/{}/{short}",
        quote(&ctx.query)
    );
    let cookie = format!("ad={language}; ah={region}; l={region}");
    Request::get(url).header("Cookie", cookie)
}

pub(super) fn ddg_weather(body: &str) -> EngineResult<EngineResponse> {
    // JSONP: `ddg_spice_forecast(\n{...});`, empty for an unknown place
    let (Some(start), Some(end)) = (body.find('('), body.rfind(')')) else {
        return Ok(EngineResponse::default());
    };
    let inner = body.get(start + 1..end).unwrap_or_default().trim();
    if inner.is_empty() {
        return Ok(EngineResponse::default());
    }
    let data = json(inner)?;
    let name = text(&data, "/location");
    if name.is_empty() {
        return Ok(EngineResponse::default());
    }
    let metadata = data
        .pointer("/weatherAlerts/metadata")
        .unwrap_or(&Value::Null);
    let language = text(metadata, "/language");
    let location = GeoLocation {
        name,
        latitude: number(metadata, "/latitude").unwrap_or_default(),
        longitude: number(metadata, "/longitude").unwrap_or_default(),
        // `en-DE`: DE (upstream: `en` too when there is no region)
        country_code: language.rsplit_once('-').map_or("", |l| l.1).to_string(),
        ..Default::default()
    };
    let reading = |item: &Value| {
        let value = |key: &str| number(item, key).unwrap_or_default();
        Reading {
            temperature: value("/temperature"),
            feels_like: value("/temperatureApparent"),
            condition: condition(WEATHERKIT, &text(item, "/conditionCode")),
            wind_from: value("/windDirection"),
            // WeatherKit's wind speed is in km/h (upstream: mi/h)
            wind_speed: value("/windSpeed"),
            wind_unit: "km/h",
            pressure: value("/pressure"),
            humidity: value("/humidity") * 100.0,
            cloud_cover: value("/cloudCover") * 100.0,
        }
    };
    let current = data.pointer("/currentWeather").unwrap_or(&Value::Null);
    let mut forecasts = Vec::new();
    for hour in array(&data, "/forecastHourly/hours") {
        let datetime = iso_date(&text(hour, "/forecastStart"));
        forecasts.push(reading(hour).item(&location, datetime));
    }
    let current = reading(current).item(&location, None);
    Ok(answer(current, forecasts, "duckduckgo weather"))
}
