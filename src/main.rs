use bevy::{prelude::*, window::WindowResolution};
use bevy::window::PrimaryWindow;
use bevy_mesh::PrimitiveTopology;
use bevy_egui::{egui, EguiContexts, EguiPlugin, EguiPrimaryContextPass};
use lyon_path::Path;
use lyon_tessellation::{
    BuffersBuilder,
    FillOptions,
    FillTessellator,
    FillVertex,
    VertexBuffers,
};
use lyon_tessellation as lyon;
use geo::{self, Area, BooleanOps, Centroid};
use noise::{Perlin, NoiseFn};

const WIDTH: f32 = 1200.0;
const HEIGHT: f32 = 1800.0;

const DENSITY_SCALE_FACTOR: f32 = 1.;
const VELOCITY_DAMPING: f32 = 0.99;
const ANGULAR_DAMPING: f32 = 0.98;
const DELTA: f32 = 0.00001_f32;

#[derive(Component)]
struct Line;

#[derive(Component)]
struct Water;

#[derive(Resource)]
struct CalcSettings {
    time: f32,
    drawing: bool,
    percent_overlap: Option<f32>,
    object_weight: f32,
    object_velocity: Vec2,
    object_angular_velocity: f32,
    object_inertia: f32,
    object_cg_x_offset: f32,
    object_cg_y_offset: f32,
    play: bool,
}

impl Default for CalcSettings {
    fn default() -> Self {
        Self {
            time: 0.0,
            drawing: false,
            percent_overlap: None,
            object_weight: 1000.0,
            object_velocity: Vec2::ZERO,
            object_angular_velocity: 0.0,
            object_inertia: 2500.0,
            object_cg_x_offset: 0.0,
            object_cg_y_offset: 0.0,
            play: false,
        }
    }
}

#[derive(Resource, Default)]
struct CalcPoints {
    points: Vec<Vec2>,
}

#[derive(Resource, Default)]
struct WaterPoints {
    points: Vec<Vec2>,
}

#[derive(Component)]
struct LineNode;

#[derive(Component)]
struct HullMesh;

#[derive(Component)]
struct HullMeshHandle(Handle<Mesh>);

#[derive(Component)]
struct WaterMesh;

#[derive(Component)]
struct WaterMeshHandle(Handle<Mesh>);

#[derive(Debug, Resource)]
struct WaterConfig {
    resolution: i32,
    amplitude: f32,
    frequency: f32,
    velocity: f32,
    perlin: Perlin,
}

impl Default for WaterConfig {
    fn default() -> Self {
        Self {
            resolution: 20,
            amplitude: 10.0,
            frequency: 5.0,
            velocity: 0.5,
            perlin: Perlin::new(42),
        }
    }
}

impl WaterConfig {
    fn with_resolution(mut self, resolution: i32) -> Self {
        self.resolution = resolution;
        self
    }
}

fn main() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "2d Buoyancy Calc".into(),
                resolution: WindowResolution::new(WIDTH as u32, HEIGHT as u32),
                ..default()
            }),
            ..Default::default()
        }))
        .add_plugins(EguiPlugin::default())
        .insert_resource(CalcSettings::default())
        .insert_resource(CalcPoints::default())
        .insert_resource(WaterPoints::default())
        .insert_resource(WaterConfig::default().with_resolution(10))
        .add_systems(Startup, setup)
        .add_systems(Update, (
            mouse_button_input, 
            regenerate_polyline, 
            update_points, 
            update_hull,
            update_time,
            update_water,
            update_water_points,
        ))
        .add_systems(EguiPrimaryContextPass, ui_system)
        .run();
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    mut wp: ResMut<WaterPoints>
) {
    commands.spawn(Camera2d);

    // Use a 2-point placeholder so Polyline2d doesn't panic on init
    commands.spawn((
        Mesh2d(meshes.add(Polyline2d::new([Vec2::ZERO, Vec2::ZERO]))),
        MeshMaterial2d(materials.add(ColorMaterial {
            color: Color::srgb(1.0, 0.0, 0.0),
            ..Default::default()
        })),
        Line,
    ));

    commands.spawn((
        Mesh2d(meshes.add(Rectangle::new(1000., 300.))),
        MeshMaterial2d(materials.add(ColorMaterial {
            color: Color::linear_rgba(0.0, 0.0, 1.0, 0.5),
            ..Default::default()
        })),
        Water,
        Visibility::Hidden,
        Transform::from_translation(Vec3::new(0., -150., 1.)),
    ));

    let mut water_points: Vec<Vec2> = Vec::new();

    for x in -6000..6000 {
        water_points.push(Vec2::new(
            x as f32 / 10., 10. * (x as f32 / 1000.).sin()
        ));
    }

    water_points.push(Vec2::new(600., -600.));
    water_points.push(Vec2::new(-600., -600.));

    let mesh = build_mesh(&water_points);
    let mesh_handle = meshes.add(Mesh::from(mesh));

    commands.spawn((
        Mesh2d(mesh_handle.clone()),
        MeshMaterial2d(materials.add(ColorMaterial {
            color: Color::srgba(0.0, 0.0, 1.0, 0.5),
            ..Default::default()
        })),
        Transform::from_xyz(0.0, 0.0, 5.0),
        WaterMesh,
    ));

    commands.spawn((
        Mesh2d(mesh_handle.clone()),
        WaterMeshHandle(mesh_handle),
    ));

    wp.points = water_points;
}

fn ui_system(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    mut contexts: EguiContexts,
    hull_query: Query<(Entity, &mut Transform), With<HullMesh>>,
    hull_mesh_handle_query: Query<Entity, With<HullMeshHandle>>,
    mut calc: ResMut<CalcSettings>,
    mut calc_points: ResMut<CalcPoints>,
    mut water_config: ResMut<WaterConfig>,
) -> Result {
    egui::Window::new("Settings").show(contexts.ctx_mut()?, |ui| {
        
        ui.label("Boat Settings");
        let draw_button = egui::Button::new("Draw");

        if ui.add_enabled(!calc.drawing, draw_button).clicked() {
            calc.drawing = true;
        }


        let can_complete = calc_points.points.len() >= 3 && calc.drawing;

        if ui
            .add_enabled(
                can_complete, 
            egui::Button::new("Complete Drawing"),
        ).clicked() {
            let mesh = build_mesh(&calc_points.points.clone());
            let mesh_handle = meshes.add(Mesh::from(mesh));

            calc.drawing = false;

            commands.spawn((
                Mesh2d(mesh_handle.clone()),
                MeshMaterial2d(materials.add(ColorMaterial {
                    color: Color::srgb(0.624, 0.271, 0.72),
                    ..Default::default()
                })),
                HullMesh,
            ));

            commands.spawn((
                Mesh2d(mesh_handle.clone()),
                HullMeshHandle(mesh_handle),
            ));
        }

        let can_overlap = match hull_query.single() {
            Ok(_) => true,
            Err(_) => false,
        };

        if ui
            .add_enabled(
                can_overlap,
                egui::Button::new("Calculate Overlap")
            ).clicked() {
                calc.percent_overlap = Some(calc_overlap(&calc_points.points));
            }

        ui.label({
            match calc.percent_overlap {
                Some(num) => format!("Percent Overlap: {:.2}%", num * 100.),
                None => "Percent Overlap: Not Calculated".to_string(),
            }
        });

        ui.label("C.G. Offset");
        ui.add(egui::Slider::new(
            &mut calc.object_cg_x_offset,
            -50.0..=50.0
        ).text("Horz. offset"));

        ui.add(egui::Slider::new(
            &mut calc.object_cg_y_offset,
            -50.0..=50.0
        ).text("Vert. offset"));

        ui.separator();

        if ui.button("Reset").clicked() {
            calc_points.points = Vec::new();
            calc.drawing = false;
            calc.percent_overlap = None;
            calc.play = false;
            for (entity, _) in hull_query {
                commands.entity(entity).despawn();
            }

            for entity in hull_mesh_handle_query {
                commands.entity(entity).despawn();
            }
        }

        if ui.button({
            if calc.play { "Pause" } else { "Play "}
        }).clicked() {
            calc.play = !calc.play;
        }

        ui.add_enabled(
            can_overlap,
        egui::Slider::new(&mut calc.object_weight, 10.0..=100000.0).text("Object Density"));
        ui.separator();
        ui.label("Water Settings");
        ui.add(egui::Slider::new(&mut water_config.amplitude, 1.0..=100.0).text("Amplitude"));
        ui.add(egui::Slider::new(&mut water_config.frequency, 1.0..=10.0).text("Frequency"));
        ui.add(egui::Slider::new(&mut water_config.velocity, 0.1..=1.0).text("Velocity"));
        ui.add(egui::Slider::new(&mut water_config.resolution, 2..=200).text("Resolution"));

    });
    Ok(())
}

fn update_time(mut calc_settings: ResMut<CalcSettings>,) {
    calc_settings.time += DELTA;
}

fn mouse_button_input(
    buttons: Res<ButtonInput<MouseButton>>,
    window_query: Query<&Window, With<PrimaryWindow>>,
    camera_query: Query<(&Camera, &GlobalTransform), With<Camera2d>>,
    mut contexts: EguiContexts,
    calc: Res<CalcSettings>,
    mut calc_points: ResMut<CalcPoints>,
) {
    if !calc.drawing { return };

    let Ok(ctx) = contexts.ctx_mut() else { return };

    if ctx.is_pointer_over_area() || ctx.wants_pointer_input() {
        return
    }
    
    if buttons.just_pressed(MouseButton::Left) {
        let Ok(window) = window_query.single() else { return };
        let Ok((camera, cam_transform)) = camera_query.single() else { return };

        if let Some(cursor_pos) = window.cursor_position() {
            // Convert window-space cursor position to world space
            if let Ok(world_pos) = camera.viewport_to_world_2d(cam_transform, cursor_pos) {
                calc_points.points.push(world_pos);
            }
        }
    } else if buttons.just_pressed(MouseButton::Right) {
        calc_points.points.pop();
    }
}

fn regenerate_polyline(
    mut commands: Commands,
    mut line_query: Query<(Entity, &Mesh2d, &mut Visibility), With<Line>>,
    point_query: Query<Entity, With<LineNode>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<ColorMaterial>>,
    calc_points: Res<CalcPoints>,
    calc_settings: Res<CalcSettings>
) {
    if !calc_points.is_changed() { return };
    if !calc_settings.is_changed() { return };

    if !calc_settings.drawing {
        for entity in &point_query {
            commands.entity(entity).despawn();

        }

        for (_entity, _mesh2d, mut visibility) in line_query.iter_mut() {
            *visibility = Visibility::Hidden;
            
        }
    } else {
        for entity in &point_query {
            commands.entity(entity).despawn();
        }

        for p in calc_points.points.iter() {
            commands.spawn((
                Mesh2d(meshes.add(Rectangle::new(5., 5.))),
                MeshMaterial2d(materials.add(ColorMaterial {
                    color: Color::srgb(0.0, 1.0, 0.0),
                    ..Default::default()
                })),
                Transform::from_translation(Vec3::new(p.x, p.y, 1.0)),
                LineNode,
            ));
        }

        for (entity, mesh2d, mut visibility) in line_query.iter_mut() {
            // Need at least 2 points for a valid polyline
            if calc_points.points.len() < 2 {
                return;
            }

            let points: Vec<Vec2> = calc_points.points.clone();
            let polyline = Polyline2d::new(points);

            meshes.remove(&mesh2d.0);
            commands.entity(entity).insert(Mesh2d(meshes.add(polyline)));
            *visibility = Visibility::Visible;
        }
        
    }

    
}

fn update_hull(
    mut meshes: ResMut<Assets<Mesh>>,
    query: Query<&HullMeshHandle>,
    calc_points: Res<CalcPoints>,
) {
    let Ok(handle) = query.single() else { return };

    if let Some(mesh) = meshes.get_mut(&handle.0) {
        *mesh = build_mesh(&calc_points.points);
    }
}

fn update_water(
    mut meshes: ResMut<Assets<Mesh>>,
    query: Query<&WaterMeshHandle>,
    water_points: Res<WaterPoints>
) {
    let Ok(handle) = query.single() else { return };

    if let Some(mesh) = meshes.get_mut(&handle.0) {
        *mesh = build_mesh(&water_points.points);
    }
}

fn update_water_points(
    mut water_points: ResMut<WaterPoints>,
    calc_settings: Res<CalcSettings>,
    water_config: Res<WaterConfig>,
) {
    water_points.points = generate_noisy_water(
        calc_settings.time,
        &water_config
    );
}

fn update_points(
    mut calc_settings: ResMut<CalcSettings>,
    mut gizmos: Gizmos,
    mut calc_points: ResMut<CalcPoints>,
    water_points: Res<WaterPoints>,
) {
    if !calc_settings.play { return };

    let shape_poly = vec2s_to_polygon(&calc_points.points);

    let water_poly: geo::Polygon<f32>;

    if water_points.points.is_empty() {
        water_poly = water_polygon();
    } else {
        water_poly = vec2s_to_polygon(&water_points.points);
    }

    let intersections = shape_poly.intersection(&water_poly);
    let overlap_area = intersections.unsigned_area();
    let total_area = shape_poly.unsigned_area();

    if let Some(shape_centroid) = shape_poly.centroid() &&
    let Some(intersection_centroid) = intersections.centroid() {
        // Calculate the Fg
        let fg = calc_settings.object_weight * DENSITY_SCALE_FACTOR;
        
        // Calculate the buoyant Fb
        let fb = intersections.unsigned_area() * DENSITY_SCALE_FACTOR;

        let fdiff = fb - fg;

        // Calculate cg and cb
        let cg = Vec2::new(
            shape_centroid.x(), 
            shape_centroid.y()) + Vec2::new(
            calc_settings.object_cg_x_offset,
            calc_settings.object_cg_y_offset,
        );
        let cb = Vec2::new(intersection_centroid.x(), intersection_centroid.y());
        let lever_arm= cb - cg;
        let torque = lever_arm.x * fb;

        calc_settings.object_velocity.y += fdiff * DELTA;
        calc_settings.object_velocity.y *= VELOCITY_DAMPING;

        calc_settings.object_angular_velocity += torque / calc_settings.object_inertia * DELTA;
        calc_settings.object_angular_velocity *= ANGULAR_DAMPING;

        let mut new_points: Vec<Vec2> = Vec::new();

        for p in &calc_points.points {
            new_points.push(
                rotate_point(&p, &cg, calc_settings.object_angular_velocity) + Vec2::new(
                    0.0, calc_settings.object_velocity.y
                )
            )
        }

        calc_points.points = new_points;


        // Debug the C.G.
        gizmos.cross(
            Vec3::new(cg.x, cg.y, 5.0),
            8.0,
            Color::srgb(1.0, 0.0, 0.0)
        );
        gizmos.circle_2d(
            Vec2::new(cg.x, cg.y),
            5.0,
            Color::srgb(1.0, 0.0, 0.0)
        );
        gizmos.arrow_2d(
            Vec2::new(cg.x, cg.y),
            Vec2::new(cg.x, cg.y - fg * 0.01),
            Color::srgb(1.0, 0.0, 0.0)
        );

        gizmos.cross(
            Vec3::new(cb.x, cb.y, 5.0),
            8.0,
            Color::srgb(0.0, 1.0, 0.0)
        );
        gizmos.circle_2d(
            Vec2::new(cb.x, cb.y),
            5.0,
            Color::srgb(0.0, 1.0, 0.0)
        );
        gizmos.arrow_2d(
            Vec2::new(cb.x, cb.y),
            Vec2::new(cb.x, cb.y + fb * 0.01),
            Color::srgb(0.0, 1.0, 0.0)
        );
        
        let percent_overlap = overlap_area / total_area;

        calc_settings.percent_overlap = Some(percent_overlap);
    } else if let Some(shape_centroid) = shape_poly.centroid() {
        // Calculate the Fg
        let fg = calc_settings.object_weight * DENSITY_SCALE_FACTOR;

        let fdiff = -fg;

        // Calculate cg and cb
        let cg = Vec2::new(
            shape_centroid.x(), 
            shape_centroid.y()) + Vec2::new(
                calc_settings.object_cg_x_offset,
                calc_settings.object_cg_y_offset
            );
        let dt = 0.00001_f32;

        calc_settings.object_velocity.y += fdiff * dt;
        calc_settings.object_velocity.y *= VELOCITY_DAMPING;

        calc_settings.object_angular_velocity *= ANGULAR_DAMPING;

        let mut new_points: Vec<Vec2> = Vec::new();

        for p in &calc_points.points {
            new_points.push(
                rotate_point(&p, &cg, calc_settings.object_angular_velocity) + Vec2::new(
                    0.0, calc_settings.object_velocity.y
                )
            )
        }

        calc_points.points = new_points;

        gizmos.cross(
            Vec3::new(cg.x, cg.y, 5.0),
            8.0,
            Color::srgb(1.0, 0.0, 0.0)
        );
        gizmos.circle_2d(
            Vec2::new(cg.x, cg.y),
            5.0,
            Color::srgb(1.0, 0.0, 0.0)
        );
        gizmos.arrow_2d(
            Vec2::new(cg.x, cg.y),
            Vec2::new(cg.x, cg.y - fg * 0.01),
            Color::srgb(1.0, 0.0, 0.0)
        );
        
        let percent_overlap = overlap_area / total_area;

        calc_settings.percent_overlap = Some(percent_overlap);
    }
}

fn build_mesh(points: &[Vec2]) -> Mesh {
    let mut builder = Path::builder();

    let first = points[0];

    builder.begin(lyon::math::point(first.x, first.y));

    for p in &points[1..] {
        builder.line_to(lyon::math::point(p.x, p.y));
    }

    builder.close();

    let path = builder.build();

    let mut geometry = VertexBuffers::new();

    let mut tessellator = FillTessellator::new();

    tessellator
        .tessellate_path(
            &path, 
            &FillOptions::default(), 
        &mut BuffersBuilder::new(
            &mut geometry,
            |vertex: FillVertex| {
                let pos = vertex.position();
                [pos.x, pos.y, 0.0]
            },
        ),
    ).unwrap();

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        Default::default(),
    );

    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, geometry.vertices);

    mesh.insert_indices(bevy::mesh::Indices::U32(geometry.indices));

    mesh
}

fn vec2s_to_polygon(points: &[Vec2]) -> geo::Polygon<f32> {
    let mut coords: Vec<(f32, f32)> =
        points.iter().map(|p| (p.x, p.y)).collect();

    // geo polygons must be closed
    if let Some(first) = coords.first().cloned() {
        coords.push(first);
    }

    geo::Polygon::new(geo::LineString::from(coords), vec![])
}

fn water_polygon() -> geo::Polygon<f32> {
    geo::Polygon::new(
        geo::LineString::from(vec![
            (-500.0, -300.0),
            ( 500.0, -300.0),
            ( 500.0,    0.0),
            (-500.0,    0.0),
            (-500.0, -300.0),
        ]),
        vec![],
    )
}

fn calc_overlap(points: &[Vec2]) -> f32 {
    let shape_poly = vec2s_to_polygon(points);
    let water_poly = water_polygon();
    let intersections = shape_poly.intersection(&water_poly);
    let overlap_area = intersections.unsigned_area();
    let total_area = shape_poly.unsigned_area();
    
    overlap_area / total_area
}

fn rotate_point(p: &Vec2, c: &Vec2, a: f32) -> Vec2 {
    Vec2::new(
        c.x + (p.x - c.x) * a.cos() - (p.y - c.y) * a.sin(),
        c.y + (p.x - c.x) * a.sin() + (p.y - c.y) * a.cos()
    )
}

fn generate_noisy_water(
    time: f32,
    water_config: &WaterConfig
) -> Vec<Vec2> {
    let mut points = Vec::new();

    let samples = water_config.resolution;

    for i in 0..samples {
        let t = i as f32 / (samples - 1) as f32;

        let x = -WIDTH * 0.5 + t * WIDTH;

        let noise_x =
            x * water_config.frequency * 0.0001
            + time * 1234.565345123 * water_config.velocity;

        let y =
            water_config.amplitude
            * water_config.perlin.get([
                noise_x as f64,
                0.0
            ]) as f32;


        points.push(Vec2::new(x, y));
    }



    points.push(Vec2::new(WIDTH * 0.5, -HEIGHT));
    points.push(Vec2::new(-WIDTH * 0.5, -HEIGHT));

    points
}