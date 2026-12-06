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
    wire full = _t14 == 3'd4;
    wire [2:0] _t12;
    wire _t35 = read != _t12;
    wire _t19 = ~full;
    wire _t20 = src_valid & _t19;
    wire [1:0] _t21 = written[1:0];
    wire [4:0] _t23 = {_t21, 3'd0};
    wire [31:0] _t25 = 32'd255 << _t23;
    wire [31:0] _t26 = ~_t25;
    wire [31:0] _t27 = words & _t26;
    wire [31:0] _t28 = {24'd0, src_data};
    wire [31:0] _t29 = _t28 << _t23;
    wire [31:0] _t30 = _t27 | _t29;
    wire [2:0] _t32 = written + 3'd1;
    wire [31:0] _t33 = _t20 ? _t30 : words;
    wire [2:0] _t34 = _t20 ? _t32 : written;
    wire _t36 = _t35 & dst_ready;
    wire [2:0] _t38 = read + 3'd1;
    wire [2:0] next_read = _t36 ? _t38 : read;
    wire [1:0] _t41 = next_read[1:0];
    wire [4:0] _t43 = {_t41, 3'd0};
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
    GrayCount__W_3__S_Pix__D_Sys read_in_w (.clk(clk), .rst(rst), .pclk(pclk), .prst(prst), .x(read), .y(_t9));
    GrayCount__W_3__S_Sys__D_Pix written_in_r (.clk(clk), .rst(rst), .pclk(pclk), .prst(prst), .x(written), .y(_t12));
    assign src_ready = ~full;
    assign dst_valid = _t35;
    assign dst_data = head;
endmodule
