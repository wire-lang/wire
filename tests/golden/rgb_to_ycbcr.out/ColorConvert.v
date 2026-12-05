`timescale 1ns / 1ns
module ColorConvert (
    input wire pix_clk,
    input wire pix_rst,
    input wire [23:0] pixel,
    input wire valid,
    input wire hsync,
    input wire vsync,
    output wire [23:0] out_pixel,
    output wire out_valid,
    output wire out_hsync,
    output wire out_vsync
);
    wire [23:0] _t9;
    wire [23:0] _t4 = _t9;
    wire _t11;
    wire _t5 = _t11;
    wire _t13;
    wire _t6 = _t13;
    wire _t15;
    wire _t7 = _t15;
    wire [23:0] _t8 = pixel;
    wire _t10 = valid;
    wire _t12 = hsync;
    wire _t14 = vsync;
    rgb_to_ycbcr__D_Pixel _i0 (.pix_clk(pix_clk), .pix_rst(pix_rst), .p(_t8), .out(_t9));
    delay__N_2__T_bool__D_Pixel _i1 (.pix_clk(pix_clk), .pix_rst(pix_rst), .x(_t10), .out(_t11));
    delay__N_2__T_bool__D_Pixel _i2 (.pix_clk(pix_clk), .pix_rst(pix_rst), .x(_t12), .out(_t13));
    delay__N_2__T_bool__D_Pixel _i3 (.pix_clk(pix_clk), .pix_rst(pix_rst), .x(_t14), .out(_t15));
    assign out_pixel = _t4;
    assign out_valid = _t5;
    assign out_hsync = _t6;
    assign out_vsync = _t7;
endmodule
