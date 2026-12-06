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
    wire _t11;
    wire _t13;
    wire _t15;
    rgb_to_ycbcr__D_Pixel _i0 (.pix_clk(pix_clk), .pix_rst(pix_rst), .p(pixel), .out(_t9));
    delay__N_2__T_bool__D_Pixel _i1 (.pix_clk(pix_clk), .pix_rst(pix_rst), .x(valid), .out(_t11));
    delay__N_2__T_bool__D_Pixel _i2 (.pix_clk(pix_clk), .pix_rst(pix_rst), .x(hsync), .out(_t13));
    delay__N_2__T_bool__D_Pixel _i3 (.pix_clk(pix_clk), .pix_rst(pix_rst), .x(vsync), .out(_t15));
    assign out_pixel = _t9;
    assign out_valid = _t11;
    assign out_hsync = _t13;
    assign out_vsync = _t15;
endmodule
