`timescale 1ns / 1ns
module AsyncFifo__T_u8__DEPTH_4__W_Sys__R_Pix (
    input wire clk,
    input wire rst,
    input wire pclk,
    input wire prst,
    input wire src_valid,
    input wire [7:0] src_data,
    input wire dst_ready,
    output wire src_ready,
    output wire dst_valid,
    output wire [7:0] dst_data
);
    reg [2:0] written;
    initial written = 3'd0;
    reg [31:0] words;
    reg [2:0] read;
    initial read = 3'd0;
    reg [7:0] head;
    wire [2:0] _t9;
    wire [2:0] _t14 = written - _t9;
    wire [2:0] _t15 = 3'd4;
    wire _t16 = _t14 == _t15;
    wire full = _t16;
    wire _t18 = ~full;
    wire _t3 = _t18;
    wire [2:0] _t12;
    wire _t35 = read != _t12;
    wire _t4 = _t35;
    wire [7:0] _t5 = head;
    wire [2:0] _t8 = read;
    wire [2:0] _t11 = written;
    wire _t19 = ~full;
    wire _t20 = src_valid & _t19;
    wire [1:0] _t21 = written[1:0];
    wire [2:0] _t22 = 3'd0;
    wire [4:0] _t23 = {_t21, _t22};
    wire [31:0] _t24 = 32'd255;
    wire [31:0] _t25 = _t24 << _t23;
    wire [31:0] _t26 = ~_t25;
    wire [31:0] _t27 = words & _t26;
    wire [31:0] _t28 = {24'd0, src_data};
    wire [31:0] _t29 = _t28 << _t23;
    wire [31:0] _t30 = _t27 | _t29;
    wire [2:0] _t31 = 3'd1;
    wire [2:0] _t32 = written + _t31;
    wire [31:0] _t33 = _t20 ? _t30 : words;
    wire [2:0] _t34 = _t20 ? _t32 : written;
    wire _t36 = _t4 & dst_ready;
    wire [2:0] _t37 = 3'd1;
    wire [2:0] _t38 = read + _t37;
    wire [2:0] _t39 = _t36 ? _t38 : read;
    wire [2:0] next_read = _t39;
    wire [1:0] _t41 = next_read[1:0];
    wire [2:0] _t42 = 3'd0;
    wire [4:0] _t43 = {_t41, _t42};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] _t44 = words >> _t43;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [7:0] _t45 = _t44[7:0];
    always @(posedge clk) begin
        if (rst) begin
            written <= 3'd0;
        end else begin
            written <= _t34;
        end
    end
    always @(posedge clk) begin
        words <= _t33;
    end
    always @(posedge pclk) begin
        if (prst) begin
            read <= 3'd0;
        end else begin
            read <= next_read;
        end
    end
    always @(posedge pclk) begin
        head <= _t45;
    end
    GrayCount__W_3__S_Pix__D_Sys read_in_w (.clk(clk), .rst(rst), .pclk(pclk), .prst(prst), .x(_t8), .y(_t9));
    GrayCount__W_3__S_Sys__D_Pix written_in_r (.clk(clk), .rst(rst), .pclk(pclk), .prst(prst), .x(_t11), .y(_t12));
    assign src_ready = _t3;
    assign dst_valid = _t4;
    assign dst_data = _t5;
endmodule
