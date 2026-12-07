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
    wire [23:0] rgb_to_ycbcr_0_out;
    wire delay_0_out;
    wire delay_1_out;
    wire delay_2_out;
    rgb_to_ycbcr__D_Pixel rgb_to_ycbcr_0 (.pix_clk(pix_clk), .pix_rst(pix_rst), .p(pixel), .out(rgb_to_ycbcr_0_out));
    delay__N_2__T_bool__D_Pixel delay_0 (.pix_clk(pix_clk), .pix_rst(pix_rst), .x(valid), .out(delay_0_out));
    delay__N_2__T_bool__D_Pixel delay_1 (.pix_clk(pix_clk), .pix_rst(pix_rst), .x(hsync), .out(delay_1_out));
    delay__N_2__T_bool__D_Pixel delay_2 (.pix_clk(pix_clk), .pix_rst(pix_rst), .x(vsync), .out(delay_2_out));
    assign out_pixel = rgb_to_ycbcr_0_out;
    assign out_valid = delay_0_out;
    assign out_hsync = delay_1_out;
    assign out_vsync = delay_2_out;
endmodule
